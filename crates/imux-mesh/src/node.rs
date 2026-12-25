//! A node: the swarm (QUIC, and TCP with Noise and Yamux), the allow
//! list that closes a stranger's connection before it says anything,
//! the guard each request passes, and the session's methods called for
//! the peers it lets through.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use crate::identity::{Keypair, PeerId};
use crate::stream::Stream;
use futures::StreamExt as _;
use futures::stream::FuturesUnordered;
use imux_kernel::Role;
use libp2p::Transport as _;
use libp2p::multiaddr::Protocol;
use libp2p::pnet::{PnetConfig, PreSharedKey};
use libp2p::request_response::{self, OutboundRequestId, ProtocolSupport, ResponseChannel};
use libp2p::swarm::behaviour::toggle::Toggle;
use libp2p::swarm::{NetworkBehaviour, SwarmEvent};
use libp2p::{
    Multiaddr, StreamProtocol, Swarm, allow_block_list, connection_limits, dcutr, gossipsub,
    identify, kad, mdns, noise, relay, tcp, yamux,
};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::config::Config;
use crate::gate::{Gate, Gated};
use crate::guard::{Guard, Let};
use crate::records::Records;
use crate::swarm::Codec;
#[cfg(feature = "wireguard")]
use crate::wg::net::Net;
use crate::wire::{self, Request, Response};

/// An answer: the method's, or why there is none.
pub type Answer = Result<Value, String>;

/// What the node is asked, from the session it runs in.
#[derive(Debug)]
pub enum Ask {
    /// Call `method` on node `node` (a peer's name or ID).
    Call {
        /// The node.
        node: String,
        /// The method.
        method: String,
        /// Its parameters.
        params: Value,
        /// The role to call with there, at most this node's own there.
        role: Option<Role>,
        /// Where the answer goes.
        reply: oneshot::Sender<Answer>,
    },
    /// Send a request as it is (tests: a hostile peer's).
    #[doc(hidden)]
    Raw {
        /// The node.
        node: String,
        /// The request.
        request: Request,
        /// Where the answer goes.
        reply: oneshot::Sender<Answer>,
    },
    /// Open a stream of `kind` on node `node`, its header's parameters
    /// `params`: a pane's (`output`, `events`, `input`, `gate`:
    /// `{"pane"}`, the focused one when none), a channel (`channel`:
    /// `{"topics"}`, JSON lines both ways), or a run (`run`: [`wire::RUN`]).
    /// A node that does not take `kind` is told apart ([`OLDER`]).
    Open {
        /// The node.
        node: String,
        /// The stream.
        kind: String,
        /// Its header's parameters.
        params: Value,
        /// Where the stream goes, open, or why not.
        reply: oneshot::Sender<Result<Stream, String>>,
    },
    /// Pane `pane` closed: no peer's any longer.
    Closed {
        /// The pane.
        pane: u64,
    },
    /// Publish `data` on the mesh's topic `topic`, signed by this node.
    Publish {
        /// The topic.
        topic: String,
        /// What it says.
        data: Value,
        /// Whether it went out, or why not.
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// Take the revocations `trust` holds that this node does not yet
    /// (the store's, kept by another of the machine's nodes): never told
    /// to the mesh again.
    Trust {
        /// The revocations.
        trust: crate::trust::Trust,
    },
    /// Revoke peer `peer` (a name or ID) here, for good, and tell the
    /// mesh (`revoke`).
    Revoke {
        /// The peer.
        peer: String,
        /// Why, for the audit trail.
        why: String,
        /// Whether it was told to the mesh, or why not.
        reply: oneshot::Sender<Result<Value, String>>,
    },
    /// Take the CA's revocation list `text`, when it checks out and is
    /// newer than the one held, and pass it on.
    Revocations {
        /// The list, as `imux mesh ca revoke` writes it.
        text: String,
        /// What it came to.
        reply: oneshot::Sender<Result<Value, String>>,
    },
    /// Take `config` as the configuration from now: peers, their roles,
    /// topics (listening, relays, mDNS and pnet need a restart).
    Reload {
        /// The configuration.
        config: Box<Config>,
        /// What changed.
        reply: oneshot::Sender<Value>,
    },
    /// The peers, and which are connected.
    Peers {
        /// Where the answer goes.
        reply: oneshot::Sender<Value>,
    },
    /// This node's key handed over (`imux mesh key rotate`): `text`, a
    /// handover from its own key, given to every peer from now on until
    /// the node restarts; without, only how far it has got.
    Rotate {
        /// The handover.
        text: Option<String>,
        /// Where the answer goes: who took it, who refused and why, who
        /// has yet to.
        reply: oneshot::Sender<Answer>,
    },
    /// The transfers of files peers have going here, and how far each is.
    Transfers {
        /// Where the answer goes.
        reply: oneshot::Sender<Value>,
    },
    /// An invitation for a node to be peer `name` with `role`, for
    /// `minutes`: its throwaway key's seed, this node's ID and where it
    /// listens ([`crate::invite`]).
    Invite {
        /// The peer's name, once it joins.
        name: String,
        /// Its role here.
        role: String,
        /// How long the invitation waits.
        minutes: u64,
        /// Where the answer goes.
        reply: oneshot::Sender<Value>,
    },
    /// Enrollment codes, one for each of `grants`, for `hours`: its
    /// throwaway keys' seeds, this node's ID, where it listens and the
    /// root's key ([`crate::enroll`]). Refused unless `[ca] issue`.
    Enroll {
        /// What each code's certificate holds.
        grants: Vec<crate::enroll::Grant>,
        /// How long the codes work.
        hours: u64,
        /// Where the answer goes.
        reply: oneshot::Sender<Value>,
    },
    /// The peers to keep channels open to, as the configuration now has
    /// them (reloaded, revoked, narrowed by certificates).
    Channels {
        /// Where the answer goes.
        reply: oneshot::Sender<Bridged>,
    },
    /// Close every connection, then answer: a node about to end says so
    /// to its peers, which would otherwise count its connections as open
    /// until they idle out, and refuse its next ones past
    /// [`MOST_PER_PEER`]. Answered at most [`LEAVE_WAIT`] later.
    Leave {
        /// Told once every connection is closed, or the wait is over.
        reply: oneshot::Sender<()>,
    },
    /// End the node: every connection closed, its listeners with it,
    /// however many hold a way to ask it (the door does). Answered as it
    /// ends.
    Stop {
        /// Told as it ends.
        reply: oneshot::Sender<()>,
    },
}

/// The connections a peer may hold here at once. Every `imux mesh run`,
/// `stream` and `channel` of a machine is a connection of its key: each
/// closes its own as it ends ([`Ask::Leave`]).
pub const MOST_PER_PEER: u32 = 4;

/// What an error opening a stream says of a node that does not take its
/// kind (an older one): the opener may do it another way.
pub const OLDER: &str = "does not take";

/// How many times a stream is opened before its peer's refusal to read
/// it is taken as an answer.
const OPEN_TRIES: u64 = 4;

/// How long [`Ask::Leave`] waits for its connections to close.
pub const LEAVE_WAIT: Duration = Duration::from_secs(1);

/// The most a node stopping waits for its connections' closes to go out
/// (SIGTERM: its session gives it 2 seconds in all).
const CLOSE_WAIT: Duration = Duration::from_millis(300);

/// Each peer to keep a channel open to, by name: its channels' topics,
/// and what it may publish here.
pub type Bridged = BTreeMap<String, (Vec<String>, Vec<String>)>;

/// The peers of `config` to keep channels open to.
#[must_use]
pub fn bridged(config: &Config) -> Bridged {
    config
        .peers
        .iter()
        .filter(|(_, peer)| !peer.channels.is_empty())
        .map(|(name, peer)| (name.clone(), (peer.channels.clone(), peer.publish.clone())))
        .collect()
}

/// An invitation a node holds ([`crate::invite`]), or an enrollment
/// code ([`crate::enroll`]).
struct Invite {
    /// The peer's name, once it joins.
    name: String,
    /// Its role here.
    role: String,
    /// Until when (Unix ms, the wall's clock: a machine asleep does not
    /// stretch it, as a monotonic clock would) its throwaway key is let
    /// through.
    until_ms: u64,
    /// Whether it was used (it works once).
    used: bool,
    /// An enrollment code's: what its certificate holds. None, an
    /// invitation's.
    grant: Option<crate::enroll::Grant>,
}

/// How often a node whose chain is due asks its issuer to renew it.
const RENEW_EVERY: Duration = Duration::from_hours(1);

/// What the node asks of the session it runs in.
#[derive(Debug)]
pub enum Local {
    /// Call `method` with `role`, for a peer.
    Call {
        /// The method.
        method: String,
        /// Its parameters.
        params: Value,
        /// The peer's role.
        role: Role,
        /// Where the answer goes.
        reply: oneshot::Sender<Answer>,
    },
    /// A request answered, for the audit trail (`mesh.audit`).
    Audited(Value),
    /// The revocations held, all of them, changed: to keep (the store,
    /// else the state folder).
    Trust(crate::trust::Trust),
    /// A peer's state (`mesh.peer`): `{name, id, connected, addr, until,
    /// at_ms}`.
    Peer(Value),
    /// A node joined by an invitation: to add as peer `name`, `{name,
    /// id, role, addr}` (`mesh.peer`'s parameters).
    Invited(Value),
    /// A peer typed into a pane: shown, so a person watching sees who.
    Typed {
        /// The peer's name.
        peer: String,
        /// The pane.
        pane: Value,
    },
    /// Something for the person at the session to see (a notice).
    Notice(String),
    /// An event from the mesh, its author allowed to publish it here:
    /// `{from, id, data}`.
    Event {
        /// The mesh topic.
        topic: String,
        /// Who published it, and what it says.
        data: Value,
    },
}

/// The audit log: a JSON line for each request answered (who, what
/// method, what pane, how it went; never what was typed or read). Always
/// written; every entry is told to the session too (`mesh.audit`), which
/// imux store keeps as a copy: the trail never hangs on whether a store
/// runs, nor on finding out that it stopped. In imux's own database
/// ([`crate::records`]), written by a thread of its own; or, with no
/// keychain, a file: past [`AUDIT_MOST`] it is moved to `audit.log.1`
/// (the one before taken away) and begun again.
#[derive(Debug)]
pub struct Audit {
    /// The log as a file, and where it is.
    file: Option<(File, PathBuf)>,
    /// The log in the database.
    kept: Option<AuditThread>,
    /// How large it grows before it is moved aside.
    most: u64,
    /// How large it is, as this node knows.
    size: u64,
    /// Strangers refused, by peer: when one was last written, and how
    /// many of its refusals were not written since ([`Audit::refusal`]).
    refused: HashMap<(PeerId, &'static str), (Instant, u64)>,
    /// This while's refusals written, since when, and those of any peer
    /// not written.
    hushed: (Instant, u32, u64),
}

/// How large the audit log grows before it is moved aside.
const AUDIT_MOST: u64 = 16 << 20;
/// How long a stranger's refusals are one line: and in that while, how
/// many strangers' refusals are written at most.
const REFUSALS: (Duration, u32) = (Duration::from_mins(1), 30);

impl Audit {
    /// The log at `path`, appended to (made only its owner may read);
    /// none, nothing is written.
    pub fn open(path: Option<&Path>) -> Result<Self, String> {
        Self::open_most(path, AUDIT_MOST)
    }

    fn open_most(path: Option<&Path>, most: u64) -> Result<Self, String> {
        let mut audit = Self {
            file: None,
            kept: None,
            most,
            size: 0,
            refused: HashMap::new(),
            hushed: (Instant::now(), 0, 0),
        };
        if let Some(path) = path {
            audit.reopen(path)?;
        }
        Ok(audit)
    }

    /// The log where `records` keeps it.
    pub fn of(records: &Records) -> Result<Self, String> {
        let Some(log) = records.audit_writer()? else {
            return Self::open(Some(&records.audit_file()));
        };
        Ok(Self {
            kept: Some(AuditThread::start(log)?),
            ..Self::open(None)?
        })
    }

    /// The log at `path` opened (again), its size taken.
    fn reopen(&mut self, path: &Path) -> Result<(), String> {
        let file = imux_kernel::dirs::private_file(path, imux_kernel::dirs::Private::Append)
            .map_err(|err| format!("{}: {err}", path.display()))?;
        self.size = file.metadata().map_or(0, |meta| meta.len());
        self.file = Some((file, path.to_owned()));
        Ok(())
    }

    /// `entry` added to the log.
    pub(crate) fn write(&mut self, entry: &Value) {
        if let Some(kept) = &self.kept {
            kept.write(entry);
            return;
        }
        // Another node on the machine may have moved the log aside (and
        // the one before it away): then this one's file is no longer the
        // log, and is opened again, or its lines would go to a file no
        // one reads.
        if let Some((file, path)) = &self.file
            && !same_file(file, path)
        {
            let path = path.clone();
            if let Err(err) = self.reopen(&path) {
                eprintln!("imux mesh: the audit log: {err}");
            }
        }
        let Some((file, _)) = &mut self.file else {
            return;
        };
        let line = format!("{entry}\n");
        // One write a line, never torn into pieces. The log is not
        // worth stopping for: a full disk shows here.
        if let Err(err) = file.write_all(line.as_bytes()) {
            eprintln!("imux mesh: the audit log: {err}");
            return;
        }
        // Its size as it is, the other nodes' lines in it too.
        self.size = file
            .metadata()
            .map_or(self.size + line.len() as u64, |meta| meta.len());
        if self.size > self.most
            && let Err(err) = self.rotate()
        {
            eprintln!("imux mesh: the audit log moved aside: {err}");
        }
    }

    /// The log, grown past its most, moved to `audit.log.1` and begun
    /// again: under `audit.log.lock`, and only when the file there is
    /// still the large one (the machine's other nodes write to it too:
    /// one of them may have moved it already, when it is only opened
    /// again).
    fn rotate(&mut self) -> Result<(), String> {
        let Some((_, path)) = &self.file else {
            return Ok(());
        };
        let path = path.clone();
        let with = |end: &str| {
            let mut name = path.as_os_str().to_owned();
            name.push(end);
            PathBuf::from(name)
        };
        let lock =
            imux_kernel::dirs::private_file(&with(".lock"), imux_kernel::dirs::Private::Append)
                .map_err(|err| format!("{}: {err}", with(".lock").display()))?;
        lock.lock().map_err(|err| err.to_string())?;
        if std::fs::metadata(&path).is_ok_and(|meta| meta.len() > self.most) {
            std::fs::rename(&path, with(".1"))
                .map_err(|err| format!("{}: {err}", path.display()))?;
        }
        self.reopen(&path)
    }

    /// Whether a stranger's refusal is written: once a while
    /// ([`REFUSALS`]) for each peer and kind (`admit`, `call`), and only
    /// so many a while (a stranger's new key each time is still few
    /// lines). When it is, how many refusals were not written since.
    fn refusal(&mut self, peer: PeerId, what: &'static str) -> Option<u64> {
        let (most_while, most) = REFUSALS;
        if self.hushed.0.elapsed() >= most_while {
            self.hushed = (Instant::now(), 0, self.hushed.2);
        }
        let hushed = &mut self.hushed;
        self.refused.retain(|_, (at, skipped)| {
            let keep = at.elapsed() < most_while;
            if !keep {
                hushed.2 += *skipped;
            }
            keep
        });
        if let Some((_, skipped)) = self.refused.get_mut(&(peer, what)) {
            *skipped += 1;
            return None;
        }
        if self.hushed.1 >= most {
            self.hushed.2 += 1;
            return None;
        }
        self.hushed.1 += 1;
        self.refused.insert((peer, what), (Instant::now(), 0));
        Some(std::mem::take(&mut self.hushed.2))
    }
}

/// What writes the audit log to the database: many lines at a time when
/// they come fast, and the node never waits for it. Dropped, it writes
/// what it was given first.
#[derive(Debug)]
struct AuditThread {
    lines: Option<std::sync::mpsc::Sender<(String, u64)>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// How many lines are written at once, and how many wait at most when
/// the database takes none (a full disk): the oldest are let go then.
const AUDIT_AT_ONCE: usize = 1000;
const AUDIT_WAITING: usize = 20_000;

impl AuditThread {
    fn start(log: crate::records::Log) -> Result<Self, String> {
        let (lines, given) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("mesh-audit".to_owned())
            .spawn(move || {
                if let Err(why) = log.move_in() {
                    eprintln!("imux mesh: the audit log's files stay: {why}");
                }
                keep_audit(&given, |lines| log.add(lines), || log.trim());
            })
            .map_err(|err| format!("the audit log: {err}"))?;
        Ok(Self {
            lines: Some(lines),
            thread: Some(thread),
        })
    }

    fn write(&self, entry: &Value) {
        let at = entry["at_ms"].as_u64().unwrap_or_else(now_ms);
        if let Some(lines) = &self.lines
            && lines.send((entry.to_string(), at)).is_err()
        {
            eprintln!("imux mesh: the audit log: its writer ended");
        }
    }
}

impl Drop for AuditThread {
    fn drop(&mut self) {
        drop(self.lines.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The lines `given` until no more can come, each added by `add` with
/// those that came meanwhile; `trim` once every [`AUDIT_AT_ONCE`]. Those
/// not taken are given again with the next.
fn keep_audit(
    given: &std::sync::mpsc::Receiver<(String, u64)>,
    add: impl Fn(&[(String, u64)]) -> Result<(), String>,
    trim: impl Fn() -> Result<(), String>,
) {
    let (mut waiting, mut since_trim) = (Vec::new(), 0);
    while let Ok(line) = given.recv() {
        waiting.push(line);
        waiting.extend(given.try_iter().take(AUDIT_AT_ONCE));
        if let Err(why) = add(&waiting) {
            let over = waiting.len().saturating_sub(AUDIT_WAITING);
            waiting.drain(..over);
            eprintln!("imux mesh: the audit log: {why} ({over} lines let go)");
            continue;
        }
        since_trim += waiting.len();
        waiting.clear();
        if since_trim >= AUDIT_AT_ONCE {
            since_trim = 0;
            if let Err(why) = trim() {
                eprintln!("imux mesh: the audit log: {why}");
            }
        }
    }
    if !waiting.is_empty()
        && let Err(why) = add(&waiting)
    {
        eprintln!(
            "imux mesh: the audit log: {} lines lost: {why}",
            waiting.len()
        );
    }
}

/// Whether `file` is the one at `path` still: not moved away, nor
/// another put there. Where that cannot be told, it is.
fn same_file(file: &File, path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        match (file.metadata(), std::fs::metadata(path)) {
            (Ok(open), Ok(there)) => open.dev() == there.dev() && open.ino() == there.ino(),
            // Gone from there: made again when opened.
            (Ok(_), Err(_)) => false,
            (Err(_), _) => true,
        }
    }
    // No file ids to compare here: the log only grows, so a file there
    // smaller than the one open (or none) is a newer one, begun after
    // this one was moved aside.
    #[cfg(not(unix))]
    {
        match (file.metadata(), std::fs::metadata(path)) {
            (Ok(open), Ok(there)) => there.len() >= open.len(),
            (Ok(_), Err(_)) => false,
            (Err(_), _) => true,
        }
    }
}

/// The node's protocols. Each that talks to a peer by itself is
/// [`Gated`]: held shut to a peer the [`Gate`] does not let in (a
/// stranger, with `[ca]`, while it has its time to present a chain), so
/// it is told and given nothing. Calls and streams are not gated so: the
/// guard checks every one (a stranger is "not allowed"; its chain comes
/// by a call). A protocol added here that talks to peers is a `Gated`
/// one, and asked as a stranger by
/// `a_stranger_to_a_ca_node_gets_nothing_from_any_protocol`
/// (tests/discovery.rs).
#[derive(NetworkBehaviour)]
struct Behaviour {
    /// Peers not on the allow list: their connections closed at once.
    /// Off when certificates admit peers (`[ca]`): a stranger may then
    /// connect, and is closed unless it presents a chain in time.
    allowed: Toggle<allow_block_list::Behaviour<allow_block_list::AllowedPeers>>,
    limits: connection_limits::Behaviour,
    calls: request_response::Behaviour<Codec>,
    streams: libp2p_stream::Behaviour,
    /// Its listen addresses, told to peers (and theirs heard), for
    /// Kademlia.
    identify: Gated<identify::Behaviour>,
    /// Peers found by ID through the bootstrap nodes.
    kad: Gated<kad::Behaviour<kad::store::MemoryStore>>,
    /// Reached through relays, when behind NAT.
    relay_client: Gated<relay::client::Behaviour>,
    /// A connection through a relay made direct, when it can be.
    dcutr: Gated<dcutr::Behaviour>,
    /// Serving as a relay (`relay = true`), for allowed peers only.
    relay: Toggle<Gated<relay::Behaviour>>,
    /// Allowed peers found on the LAN (`mdns = true`).
    mdns: Toggle<mdns::tokio::Behaviour>,
    /// Events across the mesh, each signed by its author.
    events: Gated<gossipsub::Behaviour>,
}

/// How long a stranger has to present its chain when `[ca]` was taken
/// away by a reload (the node takes strangers' connections until it
/// restarts): `[ca] wait`'s default.
const DEFAULT_WAIT: Duration = Duration::from_secs(10);

/// The most listen addresses of a peer's kept: what it tells last
/// replaces what it told before.
const MOST_HEARD: usize = 16;

/// The peers `config` lets in: its peers (by mesh.toml or a
/// certificate), bootstrap nodes and relays.
fn admitted(config: &Config) -> impl Iterator<Item = PeerId> + '_ {
    config
        .peers
        .values()
        .map(|peer| peer.id)
        .chain(config.bootstrap.iter().map(|(id, _)| *id))
        .chain(config.relays.iter().map(|(id, _)| *id))
}

/// Of the addresses a peer `told`, those kept (at most [`MOST_HEARD`]):
/// first those it is connected from (`from`: reachable, as it shows),
/// then those held already (`held`) that it still tells, then the rest
/// as likely reachable from elsewhere: public before private, private
/// before loopback, link-local and unspecified; told order kept among
/// equals. Never the order of the set it told them from (a peer of many
/// interfaces would lose its one reachable address to chance).
fn heard_kept(told: Vec<Multiaddr>, from: &[Multiaddr], held: &[Multiaddr]) -> Vec<Multiaddr> {
    let mut told: Vec<Multiaddr> = told.into_iter().fold(Vec::new(), |mut kept, addr| {
        if !kept.contains(&addr) {
            kept.push(addr);
        }
        kept
    });
    told.sort_by_key(|addr| {
        if from.contains(addr) {
            0
        } else if held.contains(addr) {
            1
        } else {
            2 + reach_rank(addr)
        }
    });
    told.truncate(MOST_HEARD);
    told
}

/// How likely `addr` is reached from elsewhere: 0 public (or a name), 1
/// private, 2 loopback, 3 link-local or unspecified.
fn reach_rank(addr: &Multiaddr) -> u8 {
    match addr.iter().next() {
        Some(Protocol::Ip4(ip)) if ip.is_unspecified() || ip.is_link_local() => 3,
        Some(Protocol::Ip4(ip)) if ip.is_loopback() => 2,
        Some(Protocol::Ip4(ip)) if ip.is_private() => 1,
        Some(Protocol::Ip6(ip)) if ip.is_unspecified() || ip.is_unicast_link_local() => 3,
        Some(Protocol::Ip6(ip)) if ip.is_loopback() => 2,
        Some(Protocol::Ip6(ip)) if ip.is_unique_local() => 1,
        _ => 0,
    }
}

/// `text` (a topic heard, or why it was refused) cut short for the
/// audit: a peer's topic may be 64 KiB.
fn said_topic(text: &str) -> std::borrow::Cow<'_, str> {
    const MOST: usize = 200;
    if text.len() <= MOST {
        return text.into();
    }
    let mut end = MOST;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end]).into()
}

/// An event heard.
struct Heard {
    /// Who signed it: none, when no one did.
    author: Option<PeerId>,
    /// What it says: its topic, data and time, as JSON.
    data: Vec<u8>,
    way: HeardBy,
}

/// How an event came, for passing it on.
enum HeardBy {
    Libp2p(gossipsub::MessageId, gossipsub::TopicHash),
    #[cfg(feature = "wireguard")]
    Wireguard(crate::wg::net::Signed),
}

impl HeardBy {
    /// Whether it came as an event on `topic` does.
    fn is_for(&self, topic: &str) -> bool {
        match self {
            Self::Libp2p(_, sent_on) => gossip_topic(topic).hash() == *sent_on,
            #[cfg(feature = "wireguard")]
            Self::Wireguard(_) => true,
        }
    }

    const fn is_libp2p(&self) -> bool {
        matches!(self, Self::Libp2p(..))
    }
}

/// `nodes`' addresses, each ending with its node.
fn named(nodes: &[(PeerId, crate::addr::Addr)]) -> Vec<String> {
    nodes
        .iter()
        .map(|(id, addr)| {
            let addr = addr.to_string();
            if addr.contains("/p2p/") {
                addr
            } else {
                format!("{addr}/p2p/{id}")
            }
        })
        .collect()
}

/// The gossipsub topic of mesh topic `topic`.
fn gossip_topic(topic: &str) -> gossipsub::IdentTopic {
    gossipsub::IdentTopic::new(format!("imux/{topic}"))
}

/// The largest event: a message, not a file.
pub(crate) const MOST_EVENT: usize = 64 * 1024;

/// A relay's limits for a circuit: long and large enough for a pane's
/// stream (libp2p's defaults, two minutes and 128 KiB, are for hole
/// punching only).
fn relay_config() -> relay::Config {
    relay::Config {
        max_circuit_duration: Duration::from_hours(1),
        max_circuit_bytes: 1 << 30,
        ..relay::Config::default()
    }
}

/// The longest a node waits before it asks a relay that went for its place
/// again.
const RESERVE_WAIT: Duration = Duration::from_secs(30);

/// A place on a relay, which this node is reached through: asked for
/// again whenever it is lost.
struct Reservation {
    relay: PeerId,
    /// What is listened on for it (`…/p2p/RELAY/p2p-circuit`).
    circuit: Multiaddr,
    /// Its listener, while it is held or being asked for.
    listener: Option<libp2p::core::transport::ListenerId>,
    /// The times it was asked for since it was last held.
    tries: u32,
    /// When to ask again, once lost.
    again: Instant,
}

impl Reservation {
    /// Lost, or not given: to be asked for again a second from now, then
    /// two, four, up to [`RESERVE_WAIT`].
    fn lost(&mut self) {
        self.listener = None;
        self.again = Instant::now() + RESERVE_WAIT.min(Duration::from_secs(1 << self.tries.min(5)));
        self.tries += 1;
    }
}

/// What waits for a peer to be found.
type Pending = Box<dyn FnOnce(&mut Node) + Send>;

/// The transfers going on a node, each a row and how far it is: shared
/// with their tasks, which tally into their own row and take it away as
/// they end.
#[derive(Default, Clone)]
struct Going(std::sync::Arc<std::sync::Mutex<Rows>>);

#[derive(Default)]
struct Rows {
    next: u64,
    rows: std::collections::BTreeMap<u64, (Value, u64, u64)>,
}

impl Going {
    fn rows(&self) -> std::sync::MutexGuard<'_, Rows> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A transfer begun: its row, until it is dropped.
    fn start(&self, said: Value) -> Row {
        let mut rows = self.rows();
        rows.next += 1;
        let id = rows.next;
        rows.rows.insert(id, (said, 0, 0));
        Row {
            going: self.clone(),
            id,
        }
    }

    /// Each transfer going, with its bytes done and the tree's.
    fn said(&self) -> Value {
        let rows = self.rows();
        let transfers: Vec<Value> = rows
            .rows
            .values()
            .map(|(said, done, total)| {
                let mut row = said.clone();
                row["done"] = (*done).into();
                row["total"] = (*total).into();
                row
            })
            .collect();
        json!({ "transfers": transfers })
    }
}

/// One transfer's row in [`Going`]: taken away when dropped.
struct Row {
    going: Going,
    id: u64,
}

impl Row {
    /// A tally that keeps the row up to date.
    fn tally(&self) -> std::sync::Arc<crate::files::Tally> {
        let (going, id) = (self.going.clone(), self.id);
        std::sync::Arc::new(crate::files::Tally::new(move |done, total| {
            if let Some(row) = going.rows().rows.get_mut(&id) {
                (row.1, row.2) = (done, total);
            }
        }))
    }
}

impl Drop for Row {
    fn drop(&mut self) {
        self.going.rows().rows.remove(&self.id);
    }
}

/// A connection forwarded for a peer: the peer told it is made (or why
/// not), then bytes both ways until either side ends, the row told how
/// many.
async fn forwarded(mut stream: Stream, conn: Result<crate::forward::Conn, String>, row: &Row) {
    let conn = match conn {
        Ok(tcp) => tcp,
        Err(why) => {
            let _ = wire::send(
                &mut stream,
                &Response {
                    ok: false,
                    result: why,
                },
            )
            .await;
            let _ = futures::AsyncWriteExt::close(&mut stream).await;
            return;
        }
    };
    let answer = Response {
        ok: true,
        result: "{}".to_owned(),
    };
    if wire::send(&mut stream, &answer).await.is_err() {
        return;
    }
    let tally = row.tally();
    crate::forward::pipe(stream, conn, |bytes| {
        tally.set(bytes);
    })
    .await;
}

/// A transfer a peer asked for, checked: run on its stream.
struct Transfer {
    /// Its row in `mesh.transfers`, while it goes.
    row: Row,
    /// `get`, `put` or `chunks`.
    op: String,
    /// Where, here (none for `chunks`).
    path: PathBuf,
    /// Whether a file with other content is replaced.
    force: bool,
    shares: crate::files::Shares,
    index: crate::files::Indexed,
}

impl Transfer {
    /// Answers the peer, then sends, takes or serves chunks.
    async fn run(self, mut stream: Stream, method: &str) {
        let answer = Response {
            ok: true,
            result: "{}".to_owned(),
        };
        if wire::send(&mut stream, &answer).await.is_err() {
            return;
        }
        let done = match self.op.as_str() {
            "chunks" => crate::files::serve_chunks(&mut stream, self.index, self.shares)
                .await
                .map(|_| crate::files::Done::default()),
            "get" => {
                crate::files::send_tree(&mut stream, self.path, self.index, Some(self.row.tally()))
                    .await
            }
            _ => {
                let landing = crate::files::Landing {
                    dest: self.path,
                    force: self.force,
                    most: self.shares.most,
                    // Chunks reused only from what the peer may read.
                    index: crate::files::within(self.index, &self.shares),
                    tally: Some(self.row.tally()),
                };
                crate::files::receive(&mut stream, landing).await
            }
        };
        if let Err(err) = done {
            eprintln!("imux mesh: a peer's {method}: {err}");
        }
        let _ = futures::AsyncWriteExt::close(&mut stream).await;
    }
}

/// The mesh's own Kademlia: not the public one.
const KAD: StreamProtocol = StreamProtocol::new("/imux/mesh/kad/1.0.0");

/// The session a node is part of.
#[derive(Debug, Clone, Default)]
pub struct Here {
    /// Its name.
    pub session: String,
    /// The imux program its panes' streams are read and written with:
    /// none, peers' streams are refused.
    pub imux: Option<PathBuf>,
    /// The revocations held when it starts (the store's, else the state
    /// folder's): what it revokes or takes after is told as
    /// [`Local::Trust`], for the extension to keep.
    pub trust: crate::trust::Trust,
    /// Its own key on a token, when it is: the token, and the session
    /// certificate it signed for the key the node runs with.
    pub token: Option<(crate::tokenkey::NodeToken, crate::cert::Cert)>,
}

/// A node whose own key is on a token: the session certificate presented
/// before its chain, renewed from the token ([`Node::renew_session`]).
struct Own {
    token: crate::tokenkey::NodeToken,
    session: crate::cert::Cert,
    /// A renewal under way, signed on a thread that may wait for a touch.
    signing: Option<oneshot::Receiver<Result<crate::cert::Cert, String>>>,
    /// When one was last begun: one that failed is tried again
    /// [`crate::tokenkey::RETRY`] on.
    tried: Option<Instant>,
}

impl Own {
    fn new((token, session): (crate::tokenkey::NodeToken, crate::cert::Cert)) -> Self {
        Self {
            token,
            session,
            signing: None,
            tried: None,
        }
    }
}

/// Each protocol's streams taken by a task that does nothing else, each
/// one's header read aside and the stream sent on to `asked`, so the
/// swarm's backlog of them (`libp2p_stream::INBOUND_BACKLOG`, imux's
/// patch: vendor/README.md) is emptied as they come. One dropped all the
/// same (a flood past it) is opened again by its peer ([`Node::open`]).
fn accept_streams(
    control: &mut libp2p_stream::Control,
    asked: &mpsc::Sender<StreamAsked>,
) -> Result<(), String> {
    for protocol in ACCEPTED {
        let mut accepted = control
            .accept(StreamProtocol::new(protocol))
            .map_err(|err| format!("streams: {err}"))?;
        let asked = asked.clone();
        tokio::spawn(async move {
            while let Some((peer, mut stream)) = accepted.next().await {
                // Its header, read aside: a peer slow to say it holds up
                // nothing else, and is dropped.
                let asked = asked.clone();
                tokio::spawn(async move {
                    let header = within(
                        HEADER_WAIT,
                        "a peer's header",
                        wire::receive::<_, Request>(&mut stream, wire::MOST_REQUEST),
                    );
                    if let Ok(Ok(request)) = header.await {
                        let _ = asked
                            .send((protocol, peer.into(), request, Stream::new(stream)))
                            .await;
                    }
                });
            }
        });
    }
    Ok(())
}

/// A pane a peer's run opened, and the peer.
type Opened = (PeerId, u64);

/// A stream a peer asked for, its header read.
type StreamAsked = (&'static str, PeerId, Request, Stream);

/// The stream protocols a node takes: runs, files, each kind of pane stream,
/// the older one shared by all, and channels.
const ACCEPTED: [&str; 9] = [
    wire::RUN,
    wire::FILE,
    wire::FORWARD,
    wire::STREAM,
    wire::STREAM_OUTPUT,
    wire::STREAM_EVENTS,
    wire::STREAM_INPUT,
    wire::STREAM_GATE,
    wire::CHANNEL,
];

/// The node's swarm: QUIC, TCP and WebSocket (a browser's), or TCP
/// alone behind a private network's key; relays reached either way.
async fn swarm(
    config: &Config,
    key: Keypair,
    gate: &Arc<Gate>,
) -> Result<Swarm<Behaviour>, String> {
    let (serve, mdns) = (config.relay, config.mdns);
    let gate = Arc::clone(gate);
    let behaviour = move |key: &libp2p::identity::Keypair, relay_client| {
        behaviour(key, relay_client, serve, mdns, &gate)
    };
    let key = libp2p::identity::Keypair::try_from(&key)?;
    let idle =
        |swarm: libp2p::swarm::Config| swarm.with_idle_connection_timeout(Duration::from_secs(60));
    let swarm = match config.pnet.as_ref().map(PreSharedKey::from) {
        None => libp2p::SwarmBuilder::with_existing_identity(key)
            .with_tokio()
            .with_tcp(
                tcp::Config::default(),
                noise::Config::new,
                yamux::Config::default,
            )
            .map_err(|err| format!("tcp: {err}"))?
            .with_quic()
            // Names in addresses (`/dns4/…`) resolved as the system does.
            .with_dns()
            .map_err(|err| format!("dns: {err}"))?
            // A browser's way in (`/ws`): the same Noise and Yamux.
            .with_websocket(noise::Config::new, yamux::Config::default)
            .await
            .map_err(|err| format!("websocket: {err}"))?
            .with_relay_client(noise::Config::new, yamux::Config::default)
            .map_err(|err| format!("relays: {err}"))?
            .with_behaviour(behaviour)
            .map_err(|err| format!("the swarm: {err}"))?
            .with_swarm_config(idle)
            .build(),
        // A private network: TCP, each connection first proving the
        // shared key (QUIC cannot carry it).
        Some(psk) => libp2p::SwarmBuilder::with_existing_identity(key)
            .with_tokio()
            .with_other_transport(move |key| {
                let noise = noise::Config::new(key)?;
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(
                    tcp::tokio::Transport::new(tcp::Config::default())
                        .and_then(move |socket, _| PnetConfig::new(psk).handshake(socket))
                        .upgrade(libp2p::core::upgrade::Version::V1)
                        .authenticate(noise)
                        .multiplex(yamux::Config::default())
                        .timeout(Duration::from_secs(20)),
                )
            })
            .map_err(|err| format!("pnet: {err}"))?
            .with_relay_client(noise::Config::new, yamux::Config::default)
            .map_err(|err| format!("relays: {err}"))?
            .with_behaviour(behaviour)
            .map_err(|err| format!("the swarm: {err}"))?
            .with_swarm_config(idle)
            .build(),
    };
    Ok(swarm)
}

/// `swarm` set up for `config`: its peers allowed and where they are,
/// its bootstrap nodes and relays, where it listens, what it subscribes
/// to.
fn prepare(
    swarm: &mut Swarm<Behaviour>,
    config: &Config,
    gate: &Gate,
) -> Result<
    (
        HashSet<libp2p::core::transport::ListenerId>,
        Vec<Reservation>,
    ),
    String,
> {
    gate.set(admitted(config));
    for peer in config.peers.values() {
        allow(swarm, peer.id);
        for addr in &peer.addrs {
            swarm.add_peer_address(peer.id.into(), addr.into());
        }
    }
    for (id, addr) in &config.bootstrap {
        // It may connect (to find peers through); it calls nothing
        // unless it is a peer with a role.
        allow(swarm, *id);
        swarm
            .behaviour_mut()
            .kad
            .add_address(&(*id).into(), addr.into());
        swarm.add_peer_address((*id).into(), addr.into());
    }
    let mut listeners = HashSet::new();
    for addr in &config.listen {
        listeners.insert(
            swarm
                .listen_on(addr.into())
                .map_err(|err| format!("listen {addr}: {}", whole(&err)))?,
        );
    }
    let mut reservations = Vec::new();
    for (id, addr) in &config.relays {
        // Reachable through it: a reservation, kept up
        // ([`Node::reserve_again`]).
        allow(swarm, *id);
        swarm.add_peer_address((*id).into(), addr.into());
        let circuit = Multiaddr::from(addr).with(Protocol::P2pCircuit);
        let listener = swarm
            .listen_on(circuit.clone())
            .map_err(|err| format!("relay {addr}: {}", whole(&err)))?;
        reservations.push(Reservation {
            relay: *id,
            circuit,
            listener: Some(listener),
            tries: 0,
            again: Instant::now(),
        });
    }
    if !config.listen.is_empty() {
        // It answers others' lookups, as it is reachable.
        swarm.behaviour_mut().kad.set_mode(Some(kad::Mode::Server));
    }
    let certified = config.ca.is_some().then_some("revocations");
    for topic in config
        .subscribe
        .iter()
        .map(String::as_str)
        .chain(["revoke"])
        .chain(certified)
    {
        swarm
            .behaviour_mut()
            .events
            .subscribe(&gossip_topic(topic))
            .map_err(|err| format!("subscribe {topic}: {err}"))?;
    }
    if !config.bootstrap.is_empty() {
        // Known to the bootstrap nodes, so others find it.
        let _ = swarm.behaviour_mut().kad.bootstrap();
    }
    Ok((listeners, reservations))
}

/// `err` with what caused it: libp2p's own words for a failed listener are
/// often empty, and say nothing of an address in use.
fn whole(err: &dyn std::error::Error) -> String {
    let mut said: Vec<String> = Vec::new();
    let mut next = Some(err);
    while let Some(err) = next {
        let text = err.to_string();
        let text = text.trim();
        // One that says its cause too is not said twice.
        if !text.is_empty() && !said.iter().any(|before| before.contains(text)) {
            said.push(text.to_owned());
        }
        next = err.source();
    }
    said.join(": ")
}

/// `listener` closed: when it was a relay's, its place is to be asked for
/// again.
fn lost(reservations: &mut [Reservation], listener: libp2p::core::transport::ListenerId) {
    let held = |held: &&mut Reservation| held.listener == Some(listener);
    if let Some(held) = reservations.iter_mut().find(held) {
        held.lost();
    }
}

/// Allows `peer` through the allow list, when there is one.
fn allow(swarm: &mut Swarm<Behaviour>, peer: PeerId) {
    if let Some(list) = swarm.behaviour_mut().allowed.as_mut() {
        list.allow_peer(peer.into());
    }
}

/// No longer allows `peer` through the allow list, when there is one.
fn disallow(swarm: &mut Swarm<Behaviour>, peer: PeerId) {
    if let Some(list) = swarm.behaviour_mut().allowed.as_mut() {
        list.disallow_peer(peer.into());
    }
}

/// The node's behaviours: `serve`, a relay too; `mdns`, peers found on
/// the LAN; each that talks to peers behind `gate` (and, without `[ca]`,
/// the allow list before it).
fn behaviour(
    key: &libp2p::identity::Keypair,
    relay_client: relay::client::Behaviour,
    serve: bool,
    mdns: bool,
    gate: &Arc<Gate>,
) -> Result<Behaviour, Box<dyn std::error::Error + Send + Sync>> {
    let listed = !gate.certified();
    let id = key.public().to_peer_id();
    let mdns = if mdns {
        Some(mdns::tokio::Behaviour::new(mdns::Config::default(), id)?)
    } else {
        None
    };
    Ok(Behaviour {
        relay_client: Gated::new(relay_client, gate),
        dcutr: Gated::new(dcutr::Behaviour::new(id), gate),
        relay: Toggle::from(
            serve.then(|| Gated::new(relay::Behaviour::new(id, relay_config()), gate)),
        ),
        mdns: Toggle::from(mdns),
        identify: Gated::new(
            identify::Behaviour::new(identify::Config::new(
                "/imux/mesh/0".to_owned(),
                key.public(),
            )),
            gate,
        ),
        kad: Gated::new(
            kad::Behaviour::with_config(
                key.public().to_peer_id(),
                kad::store::MemoryStore::new(key.public().to_peer_id()),
                kad::Config::new(KAD),
            ),
            gate,
        ),
        allowed: Toggle::from(listed.then(allow_block_list::Behaviour::default)),
        limits: connection_limits::Behaviour::new(
            connection_limits::ConnectionLimits::default()
                .with_max_pending_incoming(Some(32))
                .with_max_established(Some(512))
                .with_max_established_per_peer(Some(MOST_PER_PEER)),
        ),
        calls: request_response::Behaviour::with_codec(
            Codec,
            [(StreamProtocol::new(wire::PROTOCOL), ProtocolSupport::Full)],
            request_response::Config::default()
                .with_request_timeout(PEER_WAIT)
                .with_max_concurrent_streams(64),
        ),
        streams: libp2p_stream::Behaviour::new(),
        events: Gated::new(
            gossipsub::Behaviour::new(
                // Signed by its author, checked strictly; each one judged
                // here before it is passed on.
                gossipsub::MessageAuthenticity::Signed(key.clone()),
                gossipsub::ConfigBuilder::default()
                    .validation_mode(gossipsub::ValidationMode::Strict)
                    .validate_messages()
                    .max_transmit_size(MOST_EVENT)
                    // An event older than MOST_AGE is refused as stale
                    // (`heard`): one sent again sooner is still known here
                    // as seen, so none is taken twice.
                    .duplicate_cache_time(Duration::from_millis(2 * crate::guard::MOST_AGE))
                    .build()?,
            )?,
            gate,
        ),
    })
}

/// Milliseconds since the Unix epoch.
#[must_use]
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// A request for `method`: a fresh ID, made now.
#[must_use]
pub fn request(method: &str, params: &Value, role: Option<Role>) -> Request {
    Request {
        id: rand::random::<[u8; 16]>().to_vec(),
        at_ms: now_ms(),
        method: method.to_owned(),
        params: params.to_string(),
        role: role.map(|role| role.name().to_owned()).unwrap_or_default(),
    }
}

/// A peer's request let through, as the session answers it.
struct Asked {
    peer: PeerId,
    name: String,
    method: String,
    typed: bool,
    entry: Value,
}

/// An answer being made by the session, for a peer.
type Answering = std::pin::Pin<Box<dyn Future<Output = (Answer, AnswerTo, Asked)> + Send>>;

/// What carries a node's calls: the one place that says how its peers are
/// connected, let in, closed on, called and answered.
enum Transport {
    Libp2p {
        swarm: Box<Swarm<Behaviour>>,
        control: libp2p_stream::Control,
    },
    #[cfg(feature = "wireguard")]
    Wireguard { net: Net, key: Keypair },
}

/// A call of this node's under way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum CallId {
    Libp2p(OutboundRequestId),
    #[cfg(feature = "wireguard")]
    Wireguard(u64),
}

/// A connection to a peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum LinkId {
    Libp2p(libp2p::swarm::ConnectionId),
    #[cfg(feature = "wireguard")]
    Wireguard(u64),
}

/// Where the answer to a peer's call goes.
#[derive(Debug)]
enum AnswerTo {
    Libp2p(ResponseChannel<Response>),
    #[cfg(feature = "wireguard")]
    Wireguard(crate::wg::net::Answering),
}

/// What happened among the peers.
enum Happened {
    Libp2p(SwarmEvent<BehaviourEvent>),
    #[cfg(feature = "wireguard")]
    Wireguard(crate::wg::net::Event),
}

/// Opens streams to peers, for a task of its own.
#[derive(Clone)]
enum Opener {
    Libp2p(libp2p_stream::Control),
    #[cfg(feature = "wireguard")]
    Wireguard(crate::wg::net::Opener),
}

impl Opener {
    async fn open(&mut self, peer: PeerId, protocol: &'static str) -> Result<Stream, String> {
        match self {
            Self::Libp2p(control) => control
                .open_stream(peer.into(), StreamProtocol::new(protocol))
                .await
                .map(Stream::new)
                .map_err(|err| match err {
                    libp2p_stream::OpenStreamError::UnsupportedProtocol(_) => {
                        format!("{OLDER} {protocol}")
                    }
                    err => err.to_string(),
                }),
            #[cfg(feature = "wireguard")]
            Self::Wireguard(opener) => opener.open(peer, protocol).await,
        }
    }
}

impl Transport {
    fn id(&self) -> PeerId {
        match self {
            Self::Libp2p { swarm, .. } => (*swarm.local_peer_id()).into(),
            #[cfg(feature = "wireguard")]
            Self::Wireguard { net, .. } => net.me(),
        }
    }

    /// What its peers are reached over.
    const fn name(&self) -> &'static str {
        match self {
            Self::Libp2p { .. } => "libp2p",
            #[cfg(feature = "wireguard")]
            Self::Wireguard { .. } => "wireguard",
        }
    }

    /// What happens next. Dropped before it is ready, nothing is lost.
    async fn next(&mut self) -> Happened {
        match self {
            Self::Libp2p { swarm, .. } => Happened::Libp2p(swarm.select_next_some().await),
            #[cfg(feature = "wireguard")]
            Self::Wireguard { net, .. } => match net.event().await {
                Some(event) => Happened::Wireguard(event),
                None => std::future::pending().await,
            },
        }
    }

    /// libp2p's swarm, for what only it does.
    #[cfg_attr(
        not(feature = "wireguard"),
        expect(clippy::unnecessary_wraps, reason = "none over WireGuard")
    )]
    fn swarm(&mut self) -> Option<&mut Swarm<Behaviour>> {
        match self {
            Self::Libp2p { swarm, .. } => Some(swarm),
            #[cfg(feature = "wireguard")]
            Self::Wireguard { .. } => None,
        }
    }

    /// Lets `peer` connect, where not everyone may.
    fn allow(&mut self, peer: PeerId) {
        match self {
            Self::Libp2p { swarm, .. } => allow(swarm, peer),
            #[cfg(feature = "wireguard")]
            Self::Wireguard { net, .. } => net.allow(peer),
        }
    }

    /// No longer lets `peer` connect; closes on it.
    fn disallow(&mut self, peer: PeerId) {
        match self {
            Self::Libp2p { swarm, .. } => disallow(swarm, peer),
            #[cfg(feature = "wireguard")]
            Self::Wireguard { net, .. } => {
                net.expect(peer, false);
                net.disallow(&peer);
                net.disconnect(&peer);
            }
        }
    }

    /// Lets the holder of `code`, a code's key, connect: into a private
    /// network over WireGuard without that network's key.
    fn expect(&mut self, code: PeerId) {
        self.allow(code);
        #[cfg(feature = "wireguard")]
        if let Self::Wireguard { net, .. } = self {
            net.expect(code, true);
        }
    }

    /// The holder of `code` has to have the private network's key again.
    #[cfg_attr(
        not(feature = "wireguard"),
        expect(
            clippy::unused_self,
            clippy::missing_const_for_fn,
            reason = "WireGuard's alone"
        )
    )]
    fn unexpect(&self, code: PeerId) {
        #[cfg(feature = "wireguard")]
        if let Self::Wireguard { net, .. } = self {
            net.expect(code, false);
        }
        #[cfg(not(feature = "wireguard"))]
        let _ = code;
    }

    /// Closes `peer`'s connections.
    fn disconnect(&mut self, peer: PeerId) {
        match self {
            Self::Libp2p { swarm, .. } => {
                let _ = swarm.disconnect_peer_id(peer.into());
            }
            #[cfg(feature = "wireguard")]
            Self::Wireguard { net, .. } => net.disconnect(&peer),
        }
    }

    fn is_connected(&self, peer: &PeerId) -> bool {
        match self {
            Self::Libp2p { swarm, .. } => swarm.is_connected(&(*peer).into()),
            #[cfg(feature = "wireguard")]
            Self::Wireguard { net, .. } => net.is_connected(peer),
        }
    }

    /// The peers connected.
    fn connected(&self) -> Vec<PeerId> {
        match self {
            Self::Libp2p { swarm, .. } => {
                swarm.connected_peers().map(|peer| (*peer).into()).collect()
            }
            #[cfg(feature = "wireguard")]
            Self::Wireguard { net, .. } => net.connected(),
        }
    }

    /// Calls `peer` at `addr` from now on, too.
    fn add_address(&mut self, peer: PeerId, addr: &crate::addr::Addr) {
        match self {
            Self::Libp2p { swarm, .. } => swarm.add_peer_address(peer.into(), addr.into()),
            #[cfg(feature = "wireguard")]
            Self::Wireguard { net, .. } => {
                let Some(at) = place(addr) else {
                    return;
                };
                match (addr.relayed, addr.node) {
                    // Its relay's address: found through that one.
                    (Some(_), Some(relay)) => {
                        net.add_address(relay, at);
                        net.add_hub(relay);
                    }
                    (Some(_), None) => {}
                    (None, _) => net.add_address(peer, at),
                }
            }
        }
    }

    /// `hub` is a node the others are found and reached through.
    #[cfg(feature = "wireguard")]
    fn add_hub(&self, hub: PeerId) {
        if let Self::Wireguard { net, .. } = self {
            net.add_hub(hub);
        }
    }

    /// Where it listens, as told to people and in invitations.
    fn listening(&self) -> Vec<String> {
        match self {
            Self::Libp2p { swarm, .. } => swarm.listeners().map(ToString::to_string).collect(),
            #[cfg(feature = "wireguard")]
            Self::Wireguard { net, .. } => net
                .at()
                .map(own_address)
                .map(multiaddr)
                .into_iter()
                .chain(net.at_tcp().into_iter().map(own_address).map(tcp_multiaddr))
                .map(|at| at.to_string())
                .collect(),
        }
    }

    /// Asks `peer` `request`; its answer comes as an event, by this ID.
    fn call(&mut self, peer: PeerId, request: Request) -> CallId {
        match self {
            Self::Libp2p { swarm, .. } => CallId::Libp2p(
                swarm
                    .behaviour_mut()
                    .calls
                    .send_request(&peer.into(), request),
            ),
            #[cfg(feature = "wireguard")]
            Self::Wireguard { net, .. } => CallId::Wireguard(net.call(peer, request)),
        }
    }

    /// Answers a peer's call. Nothing, when the peer is gone.
    fn answer(&mut self, to: AnswerTo, response: Response) {
        match to {
            AnswerTo::Libp2p(channel) => {
                if let Some(swarm) = self.swarm() {
                    let _ = swarm.behaviour_mut().calls.send_response(channel, response);
                }
            }
            #[cfg(feature = "wireguard")]
            AnswerTo::Wireguard(to) => to.send(response),
        }
    }

    fn opener(&self) -> Opener {
        match self {
            Self::Libp2p { control, .. } => Opener::Libp2p(control.clone()),
            #[cfg(feature = "wireguard")]
            Self::Wireguard { net, .. } => Opener::Wireguard(net.opener()),
        }
    }

    /// What the transport needs done now and then.
    #[cfg(feature = "wireguard")]
    fn tick(&self) {
        // Not signed, it is tried again the next time: the vouch held is
        // good for hours yet.
        if let Self::Wireguard { net, key } = self {
            let _ = net.renew(key, now_ms() / 1000);
        }
    }

    /// The event heard by `way` from `from` is taken, and passed on, or
    /// not.
    fn judged(&mut self, way: HeardBy, from: PeerId, taken: bool) {
        match (self, way) {
            (Self::Libp2p { swarm, .. }, HeardBy::Libp2p(id, _)) => {
                let acceptance = if taken {
                    gossipsub::MessageAcceptance::Accept
                } else {
                    gossipsub::MessageAcceptance::Reject
                };
                swarm
                    .behaviour_mut()
                    .events
                    .report_message_validation_result(&id, &from.into(), acceptance);
            }
            #[cfg(feature = "wireguard")]
            (Self::Wireguard { net, .. }, HeardBy::Wireguard(event)) if taken => {
                net.pass_on(&event, &from);
            }
            #[cfg(feature = "wireguard")]
            _ => {}
        }
    }

    /// Publishes `payload` on `topic`, signed by this node.
    fn publish(&mut self, topic: &str, payload: String) -> Result<(), String> {
        match self {
            Self::Libp2p { swarm, .. } => swarm
                .behaviour_mut()
                .events
                .publish(gossip_topic(topic), payload)
                .map(|_| ())
                .map_err(|err| err.to_string()),
            #[cfg(feature = "wireguard")]
            Self::Wireguard { net, key } => {
                if payload.len() > MOST_EVENT {
                    return Err("too long".to_owned());
                }
                net.publish(payload.as_bytes(), key)
            }
        }
    }

    /// Tells `peer` alone the event `said`.
    #[cfg(feature = "wireguard")]
    fn tell(&self, peer: PeerId, said: &Value) {
        if let Self::Wireguard { net, key } = self {
            // Not signed, it is told when they next connect.
            let _ = net.tell(peer, said.to_string().as_bytes(), key);
        }
    }

    /// `peer` out of the routing table.
    fn forget_route(&mut self, peer: PeerId) {
        if let Some(swarm) = self.swarm() {
            swarm.behaviour_mut().kad.remove_peer(&peer.into());
        }
    }
}

/// The address `addr` is listened on over WireGuard, and whether over TCP.
#[cfg(feature = "wireguard")]
fn listen_at(addr: &crate::addr::Addr) -> Option<(std::net::SocketAddr, bool)> {
    use crate::addr::{Host, Over};
    match (&addr.host, addr.over, addr.relayed) {
        (Host::Ip(ip), Over::Quic, None) => Some(((*ip, addr.port).into(), false)),
        (Host::Ip(ip), Over::Tcp, None) => Some(((*ip, addr.port).into(), true)),
        _ => None,
    }
}

/// Where `addr` is called over WireGuard: nowhere for a `WebSocket`.
#[cfg(feature = "wireguard")]
fn place(addr: &crate::addr::Addr) -> Option<crate::wg::net::Place> {
    use crate::addr::{Host, Over};
    let host = match &addr.host {
        Host::Ip(ip) => ip.to_string(),
        Host::Dns(name) | Host::Dns4(name) | Host::Dns6(name) => name.clone(),
    };
    let tcp = match addr.over {
        Over::Quic => false,
        Over::Tcp => true,
        Over::Ws | Over::Wss => return None,
    };
    Some(crate::wg::net::Place {
        host,
        port: addr.port,
        tcp,
    })
}

/// `at` as addresses are told until libp2p goes.
#[cfg(feature = "wireguard")]
fn multiaddr(at: std::net::SocketAddr) -> Multiaddr {
    Multiaddr::from(at.ip())
        .with(Protocol::Udp(at.port()))
        .with(Protocol::QuicV1)
}

/// `at`, or for every address of the machine's the one it has on the way
/// out: what another is told to call. Nothing is sent to find it.
#[cfg(feature = "wireguard")]
fn own_address(at: std::net::SocketAddr) -> std::net::SocketAddr {
    use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
    if !at.ip().is_unspecified() {
        return at;
    }
    let found = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).and_then(|socket| {
        // An address kept for examples: only the way there is asked.
        socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9))?;
        socket.local_addr()
    });
    found.map_or(at, |own| SocketAddr::new(own.ip(), at.port()))
}

#[cfg(feature = "wireguard")]
fn tcp_multiaddr(at: std::net::SocketAddr) -> Multiaddr {
    Multiaddr::from(at.ip()).with(Protocol::Tcp(at.port()))
}

/// The way to a peer, as addresses are told until libp2p goes.
#[cfg(feature = "wireguard")]
fn way(way: crate::wg::net::Way) -> Multiaddr {
    use crate::wg::net::Way;
    match way {
        Way::At(at) => multiaddr(at),
        Way::Hub(hub) => Multiaddr::empty()
            .with(Protocol::P2p(hub.into()))
            .with(Protocol::P2pCircuit),
    }
}

/// What a node starts with: its transport, its peers told to it, and where
/// it listens.
struct Up {
    net: Transport,
    listening: Vec<Multiaddr>,
    listeners: HashSet<libp2p::core::transport::ListenerId>,
    reservations: Vec<Reservation>,
}

/// Over WireGuard, as `config` says.
#[cfg(feature = "wireguard")]
async fn up_over_wireguard(config: &Config, key: Keypair, gate: &Arc<Gate>) -> Result<Up, String> {
    let (mut at, mut tcp) = (None, Vec::new());
    for addr in &config.listen {
        match listen_at(addr) {
            Some((on, true)) => tcp.push(on),
            Some((on, false)) if at.is_none() => at = Some(on),
            Some(_) => return Err("listen: one UDP address, over WireGuard".to_owned()),
            None => return Err(format!("listen {addr}: an IP address, over UDP or TCP")),
        }
    }
    gate.set(admitted(config));
    let setup = crate::wg::net::Setup {
        identity: &key,
        network: config.pnet.as_ref(),
        allowed: (!gate.certified()).then(|| admitted(config).collect()),
        gate: Arc::clone(gate),
        hub: config.relay,
        joins: config.joins,
        served: &ACCEPTED,
        now: now_ms() / 1000,
    };
    let any = std::net::SocketAddr::from(([0, 0, 0, 0], 0));
    let net = Net::listen(at.unwrap_or(any), setup).await?;
    let mut listening = match at {
        None => Vec::new(),
        Some(_) => vec![multiaddr(net.at().map_err(|err| err.to_string())?)],
    };
    for on in tcp {
        let on = net.listen_tcp(on).await?;
        listening.push(tcp_multiaddr(on));
    }
    let mut net = Transport::Wireguard { net, key };
    for peer in config.peers.values() {
        net.allow(peer.id);
        for addr in &peer.addrs {
            net.add_address(peer.id, addr);
        }
    }
    for (id, addr) in config.bootstrap.iter().chain(&config.relays) {
        net.add_address(*id, addr);
        net.add_hub(*id);
    }
    if config.mdns
        && let Transport::Wireguard { net, .. } = &net
    {
        net.find_on_lan(crate::wg::lan::GROUP, std::net::Ipv4Addr::UNSPECIFIED)?;
    }
    Ok(Up {
        net,
        listening,
        listeners: HashSet::new(),
        reservations: Vec::new(),
    })
}

/// Over libp2p, as `config` says; what peers open sent to `asked`.
async fn up_over_libp2p(
    config: &Config,
    key: Keypair,
    gate: &Arc<Gate>,
    asked: &mpsc::Sender<StreamAsked>,
) -> Result<Up, String> {
    let mut swarm = swarm(config, key, gate).await?;
    let (listeners, mut reservations) = prepare(&mut swarm, config, gate)?;
    // Where it listens (a port of 0 is chosen now): known before
    // anyone is told, each listener up (by its id: a wildcard gives
    // an address an interface, a relay's circuit is not its own).
    // Its addresses after these are taken as they come (the swarm's `NewListenAddr`).
    let mut listening = Vec::new();
    let mut up = HashSet::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while up.len() < listeners.len() {
        match tokio::time::timeout_at(deadline, swarm.select_next_some()).await {
            Ok(SwarmEvent::NewListenAddr {
                listener_id,
                address,
            }) if listeners.contains(&listener_id) => {
                up.insert(listener_id);
                listening.push(address);
            }
            Ok(SwarmEvent::ListenerError { error, .. }) => return Err(error.to_string()),
            Ok(SwarmEvent::ListenerClosed { listener_id, .. }) => {
                lost(&mut reservations, listener_id);
            }
            Ok(_) => {}
            Err(_) => return Err("no address to listen on came up".to_owned()),
        }
    }
    if config.relay {
        // A relay tells its clients where it is: where it listens.
        for addr in &listening {
            swarm.add_external_address(addr.clone());
        }
    }
    let mut control = swarm.behaviour().streams.new_control();
    accept_streams(&mut control, asked)?;
    Ok(Up {
        net: Transport::Libp2p {
            swarm: Box::new(swarm),
            control,
        },
        listening,
        listeners,
        reservations,
    })
}

/// A node, running.
pub struct Node {
    /// The peers, and what carries its calls to them.
    net: Transport,
    /// The peers as they are: [`Node::file`] and [`Node::admitted`]
    /// together ([`effective`]), one entry a key. Never changed but by
    /// [`Node::rebuild`].
    config: Config,
    /// `mesh.toml` as last read: what a reload replaces, nothing else.
    file: Config,
    /// The peers admitted by a certificate, by key: their name and what
    /// the certificate grants. A reload leaves them.
    admitted: BTreeMap<PeerId, (String, crate::config::Peer)>,
    guard: Guard,
    local: mpsc::Sender<Local>,
    audit: Audit,
    waiting: HashMap<CallId, oneshot::Sender<Answer>>,
    answering: FuturesUnordered<Answering>,
    /// The handovers peers gave, checked, as taken: [`handed_over`].
    handed: Vec<crate::handover::Handover>,
    /// When this node took each handover a peer gave it (by its new
    /// key), by its own clock: a key handed over to waits
    /// [`crate::handover::BETWEEN_S`] from then, whatever date the
    /// handover says. (One kept already, read again, goes by its date.)
    handed_here: HashMap<PeerId, u64>,
    /// What ends the handovers' graces.
    handed_seen: HandedSeen,
    /// This node's own key handed over, while it runs the old one.
    handing: Option<Handing>,
    /// The peers' answers to it.
    handing_answers: FuturesUnordered<HandingAnswer>,
    /// Leaving ([`Ask::Leave`]): who to tell once every connection is
    /// closed, and since when.
    leaving: Option<(oneshot::Sender<()>, Instant)>,
    here: Here,
    /// The streams peers opened, each with its header read.
    headers: mpsc::Receiver<StreamAsked>,
    /// The panes peers' runs opened ([`Node::run_asked`]), told here to be
    /// theirs as a `pane.open` of theirs is.
    ran: (mpsc::Sender<Opened>, mpsc::Receiver<Opened>),
    /// Lookups under way, by the peer looked for.
    lookups: HashMap<kad::QueryId, PeerId>,
    /// What waits for a peer to be found.
    queued: HashMap<PeerId, Vec<Pending>>,
    /// Peers this node's chain was presented to, or is being: what waits
    /// for that.
    presented: HashMap<PeerId, Option<Vec<Pending>>>,
    /// The peers last told connected (`mesh.peer`), by the name told:
    /// one let go before its connection closed is told gone by it.
    told_connected: HashMap<PeerId, String>,
    /// Chains presented, by their request.
    presenting: HashMap<CallId, PeerId>,
    /// Peers an old chain is being presented to (the chain renewed
    /// meanwhile): the new one presented once that is answered.
    stale: HashSet<PeerId>,
    /// Peers connected that are not let in yet: when they connected.
    unproven: HashMap<PeerId, Instant>,
    /// Invitations, by their throwaway key: the peer's name and role, and
    /// until when the key is let through (an invitation used: a few
    /// seconds, for its answer to go out, refused again meanwhile).
    invites: HashMap<PeerId, Invite>,
    /// This node's chain's renewal asked of its issuer: the answer to
    /// come, and when it was asked (asked again an hour on, not before).
    renewing: (Option<oneshot::Receiver<Answer>>, Option<Instant>),
    /// Its own key on a token: the session certificate it runs with.
    own: Option<Own>,
    /// Who is let in ([`admitted`]): every protocol that talks to a peer
    /// by itself holds a stranger's connection shut ([`Gated`]). It holds
    /// the peers barred too ([`Gate::bars`]: revoked here, or by the CA's
    /// list), the one record every way in reads ([`Node::bar`]).
    gate: Arc<Gate>,
    /// Where each peer's connections come from: what it tells of its
    /// addresses, these kept first ([`Node::listens_at`]).
    remotes: HashMap<PeerId, HashMap<LinkId, Multiaddr>>,
    /// The connections whose peers were told the revocations held.
    #[cfg(feature = "wireguard")]
    told_revocations: HashSet<(PeerId, LinkId)>,
    /// The session sides of channels peers opened here.
    channels: Channels,
    /// The pane streams each peer has open here.
    streams: Counts,
    /// The runs each peer has going here.
    runs: Counts,
    /// The transfers of files each peer has going (`imux cp`).
    files: Counts,
    /// Those transfers, and how far each is (`mesh.transfers`).
    going: Going,
    /// Its forwards for peers (`imux forward`).
    forwarding: Forwarding,
    /// Records for the session its full queue had no room for, in order:
    /// sent as room comes, never dropped ([`Node::keep`]).
    unsent: std::collections::VecDeque<Local>,
    /// Messages for the session its full queue dropped, since last said.
    dropped: u64,
    /// When the drops were last said.
    dropped_said: Option<Instant>,
    /// Its own listeners (mesh.toml's `listen`, not a relay's circuit).
    listeners: HashSet<libp2p::core::transport::ListenerId>,
    /// Its places on the relays it is reached through.
    reservations: Vec<Reservation>,
    /// The CA's revocation list held: the newest that checked out.
    crl: crate::cert::Revocations,
    /// Each admitted peer's chain, its serials and keys: revoking any
    /// ends it.
    chains: HashMap<PeerId, Chain>,
    /// Each admitted peer's chain, as it presented it: checked again
    /// when the configuration changes (`[ca]`'s root, most or tags).
    proofs: HashMap<PeerId, String>,
}

/// What [`Node::start`] gives: where to ask it, where it listens.
#[derive(Debug)]
pub struct Started {
    /// Where to ask it.
    pub asks: mpsc::Sender<Ask>,
    /// Its peer ID.
    pub id: PeerId,
    /// Where it listens.
    pub listening: Vec<Multiaddr>,
}

impl Node {
    /// Starts a node of `config` with `key`, for the session `here`, on the current Tokio
    /// runtime: it runs until every [`Started::asks`] is dropped. The
    /// session's methods are asked of `local`.
    pub async fn start(
        config: Config,
        key: Keypair,
        here: Here,
        local: mpsc::Sender<Local>,
        audit: Audit,
    ) -> Result<Started, String> {
        let gate = Gate::new(config.ca.is_some());
        for peer in &here.trust.revoked {
            gate.bar(*peer);
        }
        let config = without(config, |id| gate.bars(id));
        let (asked_streams, headers) = mpsc::channel(64);
        #[cfg(feature = "wireguard")]
        let up = if config.wireguard {
            up_over_wireguard(&config, key, &gate).await?
        } else {
            up_over_libp2p(&config, key, &gate, &asked_streams).await?
        };
        #[cfg(not(feature = "wireguard"))]
        let up = up_over_libp2p(&config, key, &gate, &asked_streams).await?;
        let Up {
            net,
            listening,
            listeners,
            reservations,
        } = up;
        let id = net.id();
        let (asks, asked) = mpsc::channel(256);
        let node = Self {
            net,
            guard: Guard::new(&config, &here.session),
            own: here.token.clone().map(Own::new),
            here,
            headers,
            ran: mpsc::channel(64),
            lookups: HashMap::new(),
            remotes: HashMap::new(),
            #[cfg(feature = "wireguard")]
            told_revocations: HashSet::new(),
            presented: HashMap::new(),
            told_connected: HashMap::new(),
            presenting: HashMap::new(),
            stale: HashSet::new(),
            unproven: HashMap::new(),
            invites: HashMap::new(),
            renewing: (None, None),
            gate,
            listeners,
            reservations,
            channels: Channels::default(),
            streams: Counts::new("streams"),
            runs: Counts::new("runs"),
            files: Counts::new("transfers"),
            going: Going::default(),
            forwarding: Forwarding::new(),
            unsent: std::collections::VecDeque::new(),
            dropped: 0,
            dropped_said: None,
            crl: crate::cert::Revocations::default(),
            chains: HashMap::new(),
            proofs: HashMap::new(),
            queued: HashMap::new(),
            file: config.clone(),
            admitted: BTreeMap::new(),
            config,
            local,
            audit,
            waiting: HashMap::new(),
            answering: FuturesUnordered::new(),
            handed: Vec::new(),
            handed_here: HashMap::new(),
            handed_seen: HandedSeen::default(),
            handing: None,
            handing_answers: FuturesUnordered::new(),
            leaving: None,
        };
        let mut node = node;
        // The lists held: the one mesh.toml names, and those taken before
        // (the store's, else the state folder's), read again, not kept
        // again.
        let kept = node.here.trust.revocations.clone();
        let named = node
            .config
            .ca
            .as_ref()
            .and_then(|ca| ca.revocations.clone());
        if let Some(text) = named {
            node.take_revocations_told(&text, "the CA's", Keep::No);
        }
        for text in kept {
            node.take_revocations_told(&text, "one kept", Keep::No);
        }
        // The handovers taken before: peers known by their new keys.
        node.take_handovers(&node.here.trust.handovers.clone());
        tokio::spawn(node.run(asked));
        Ok(Started {
            asks,
            id,
            listening,
        })
    }

    async fn run(mut self, mut asked: mpsc::Receiver<Ask>) {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    self.told_kept();
                    self.drop_unproven();
                    self.reserve_again();
                    #[cfg(feature = "wireguard")]
                    self.net.tick();
                    #[cfg(feature = "wireguard")]
                    self.tell_revocations();
                    self.forget_old_invites();
                    self.renew_own();
                    self.renew_session();
                    self.expire();
                    self.left();
                }
                Some((protocol, peer, request, stream)) = self.headers.recv() => {
                    self.opened(protocol, peer, &request, stream);
                }
                Some((peer, pane)) = self.ran.1.recv() => self.guard.opened(&peer, pane),
                event = self.net.next() => self.happened(event),
                ask = asked.recv() => match ask {
                    Some(Ask::Stop { reply }) => {
                        // The records still waiting: room given them a
                        // while (the extension's loop takes them), then
                        // the node ends.
                        let deadline = Instant::now() + Duration::from_millis(500);
                        while !self.unsent.is_empty() && Instant::now() < deadline {
                            self.told_kept();
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                        let peers: Vec<PeerId> = self.net.connected();
                        for peer in peers {
                            self.net.disconnect(peer);
                        }
                        // The swarm driven a moment more, so each close is
                        // sent: its peers see it go at once, not when the
                        // connection times out (a node stopped shows gone
                        // in their trees). What comes meanwhile is dropped.
                        let deadline = Instant::now() + CLOSE_WAIT;
                        while !self.net.connected().is_empty() {
                            let left = deadline.saturating_duration_since(Instant::now());
                            if left.is_zero()
                                || tokio::time::timeout(left, self.net.next())
                                    .await
                                    .is_err()
                            {
                                break;
                            }
                        }
                        // Told once its swarm (its listeners) is gone, so
                        // a node started after it may take its addresses.
                        drop(self);
                        let _ = reply.send(());
                        return;
                    }
                    Some(ask) => self.ask(ask),
                    None => return,
                },
                Some((name, answer)) = self.handing_answers.next(),
                    if !self.handing_answers.is_empty() => self.handed_to(name, answer),
                Some((answer, channel, asked)) = self.answering.next(),
                    if !self.answering.is_empty() =>
                {
                    self.answered(answer, channel, asked);
                }
            }
        }
    }

    /// A stream a peer opened, its header read.
    fn opened(&mut self, protocol: &'static str, peer: PeerId, request: &Request, stream: Stream) {
        if protocol == wire::CHANNEL {
            self.channel_asked(peer, request, stream);
        } else if protocol == wire::RUN {
            self.run_asked(peer, request, stream);
        } else if protocol == wire::FILE {
            self.file_asked(peer, request, stream);
        } else if protocol == wire::FORWARD {
            self.forward_asked(peer, request, stream);
        } else if wire::stream_kind(protocol).is_some_and(|kind| kind != request.method) {
            refuse(stream, format!("{} on {protocol}", request.method));
        } else {
            self.stream_asked(peer, request, stream);
        }
    }

    fn happened(&mut self, event: Happened) {
        match event {
            Happened::Libp2p(event) => self.event(event),
            #[cfg(feature = "wireguard")]
            Happened::Wireguard(event) => self.wireguard_event(event),
        }
    }

    #[cfg(feature = "wireguard")]
    fn wireguard_event(&mut self, event: crate::wg::net::Event) {
        use crate::wg::net::Event;
        match event {
            Event::Connected {
                peer,
                connection,
                at,
            } => self.arrived(peer, LinkId::Wireguard(connection), &way(at)),
            Event::Moved {
                peer,
                connection,
                at,
            } => {
                if let Some(links) = self.remotes.get_mut(&peer) {
                    links.insert(LinkId::Wireguard(connection), way(at));
                }
            }
            Event::Closed {
                peer,
                connection,
                left,
            } => self.departed(peer, LinkId::Wireguard(connection), left == 0),
            Event::Asked {
                peer,
                request,
                answer,
            } => self.request(peer, &request, AnswerTo::Wireguard(answer)),
            Event::Answered { call, answer } => {
                self.call_answered(CallId::Wireguard(call), answer);
            }
            Event::Opened {
                peer,
                protocol,
                request,
                stream,
            } => self.opened(protocol, peer, &request, stream),
            Event::Heard {
                from,
                author,
                event,
            } => {
                let heard = Heard {
                    author: Some(author),
                    data: event.said().to_vec(),
                    way: HeardBy::Wireguard(event),
                };
                self.heard(from, heard);
            }
        }
    }

    /// Tells the peers newly connected, once let in, the revocations held:
    /// one that was away when they were published has them all the same.
    #[cfg(feature = "wireguard")]
    fn tell_revocations(&mut self) {
        if !matches!(self.net, Transport::Wireguard { .. }) {
            return;
        }
        let remotes = &self.remotes;
        self.told_revocations
            .retain(|(peer, link)| remotes.get(peer).is_some_and(|all| all.contains_key(link)));
        if self.config.ca.is_none() || self.here.trust.revocations.is_empty() {
            return;
        }
        let untold: Vec<(PeerId, LinkId)> = self
            .remotes
            .iter()
            .filter(|(peer, _)| self.gate.lets_in(peer))
            .flat_map(|(peer, links)| links.keys().map(|link| (*peer, *link)))
            .filter(|told| !self.told_revocations.contains(told))
            .collect();
        for (peer, link) in untold {
            for list in &self.here.trust.revocations {
                let said = json!({ "topic": "revocations", "data": list, "at_ms": now_ms() });
                self.net.tell(peer, &said);
            }
            self.told_revocations.insert((peer, link));
        }
    }

    /// This node's peer ID.
    fn id(&self) -> PeerId {
        self.net.id()
    }

    /// Leaving: told once no connection is left, or [`LEAVE_WAIT`] is
    /// over.
    fn left(&mut self) {
        let over = self.leaving.as_ref().is_some_and(|(_, since)| {
            self.net.connected().is_empty() || since.elapsed() >= LEAVE_WAIT
        });
        if over && let Some((reply, _)) = self.leaving.take() {
            let _ = reply.send(());
        }
    }

    /// The session answered a peer's request: kept, audited, sent.
    fn answered(&mut self, answer: Answer, channel: AnswerTo, mut asked: Asked) {
        let response = match answer {
            Ok(value) => {
                asked.entry["status"] = "ok".into();
                let pane = value.get("pane").cloned().unwrap_or(Value::Null);
                if matches!(asked.method.as_str(), "pane.open" | "pane.popup")
                    && let Some(pane) = pane.as_u64()
                {
                    self.guard.opened(&asked.peer, pane);
                }
                if asked.typed {
                    self.tell(Local::Typed {
                        peer: asked.name,
                        pane,
                    });
                }
                Response {
                    ok: true,
                    result: value.to_string(),
                }
            }
            Err(why) => {
                asked.entry["status"] = format!("failed: {why}").into();
                Response {
                    ok: false,
                    result: why,
                }
            }
        };
        self.audited(asked.entry);
        // The peer gone: its answer has nowhere to go.
        self.net.answer(channel, response);
    }

    /// The revocations `trust` holds that this node does not yet, taken:
    /// never told to the mesh again.
    fn take_trust(&mut self, trust: crate::trust::Trust) {
        for peer in trust.revoked {
            if !self.here.trust.revoked.contains(&peer) {
                self.revoke(peer, "revoked as the store keeps it");
            }
        }
        for text in trust.revocations {
            if !self.here.trust.revocations.contains(&text) {
                self.here.trust.revocations.push(text.clone());
                self.take_revocations_told(&text, "one kept", Keep::No);
            }
        }
        self.take_handovers(&trust.handovers);
    }

    /// `mesh.revoke`: `peer` (a name or an ID) revoked here, and told to
    /// the mesh.
    fn revoke_asked(&mut self, peer: &str, why: &str) -> Answer {
        let Some(id) = self
            .config
            .peer(peer)
            .map(|(_, known)| known.id)
            .or_else(|| peer.parse().ok())
        else {
            return Err(format!("{peer}: no such peer"));
        };
        self.revoke(id, &format!("revoked here: {why}"));
        // Told to the mesh: each node that lets this one publish
        // `revoke` revokes it too.
        let told = self.publish("revoke", &json!({ "id": id.to_string(), "why": why }));
        Ok(json!({
            "revoked": id.to_string(),
            "told": told.is_ok(),
            "why_not": told.err(),
        }))
    }

    /// Handovers `texts` (the trust record's), each not held yet checked
    /// and held: its peer known by its new key from now on.
    fn take_handovers(&mut self, texts: &[String]) {
        let mut taken = false;
        for text in texts {
            let text = text.trim();
            match crate::handover::check(text) {
                Ok(handover) if handover.ahead(now_ms() / 1000) => {
                    eprintln!("imux mesh: a handover kept: dated ahead of this clock");
                }
                Ok(handover) => {
                    if !self.here.trust.handovers.iter().any(|held| held == text) {
                        self.here.trust.handovers.push(text.to_owned());
                    }
                    if !self.handed.contains(&handover) {
                        self.handed.push(handover);
                        taken = true;
                    }
                }
                Err(err) => eprintln!("imux mesh: a handover kept: {err}"),
            }
        }
        if taken {
            let _ = self.rebuild();
        }
    }

    /// `mesh.handover`: a peer's key handed over, given by that key.
    /// Taken only from a peer known here, about its own key, to a key
    /// neither revoked here nor another peer's; kept with the
    /// revocations, its peer known by the new key from now on.
    fn handover_asked(&mut self, peer: PeerId, request: &Request) -> Response {
        let refused = |why: String| Response {
            ok: false,
            result: why,
        };
        // A peer of the file's (or a key one handed over to): an admitted
        // certificate's key is its CA's to change, and nothing here would
        // take its handover but keep it.
        let Some(name) = self
            .config
            .name_of(&peer)
            .filter(|_| !self.chains.contains_key(&peer))
            .map(str::to_owned)
        else {
            return refused("mesh.handover: only from a peer known here".to_owned());
        };
        let text = crate::guard::fresh(request.at_ms, now_ms())
            .map_err(str::to_owned)
            .and_then(|()| {
                serde_json::from_str::<Value>(&request.params).map_err(|err| err.to_string())
            })
            .and_then(|params| {
                params["text"]
                    .as_str()
                    .map(|text| text.trim().to_owned())
                    .ok_or_else(|| "mesh.handover takes {text}".to_owned())
            });
        let checked = text.and_then(|text| {
            let handover = crate::handover::check(&text)?;
            if handover.old != peer {
                return Err("a handover of another key than the one asking".to_owned());
            }
            if self.barred(&handover.new) {
                return Err(format!("{}: revoked here", handover.new));
            }
            let held = self.handed.contains(&handover);
            if held {
                return Ok((text, handover, held));
            }
            if self.config.name_of(&handover.new).is_some() {
                return Err(format!("{}: another peer's key here", handover.new));
            }
            let now_s = now_ms() / 1000;
            if handover.ahead(now_s) {
                return Err("a handover dated ahead of this node's clock".to_owned());
            }
            // Each is kept for good: one a key, and a key handed over to
            // not handed over again for a day, so none piles them up.
            if self.handed.iter().any(|taken| taken.old == peer) {
                return Err("this key is handed over already".to_owned());
            }
            // From when it was taken here, too: a handover dated long ago
            // waits no less.
            if self.handed.iter().any(|taken| {
                let since = self
                    .handed_here
                    .get(&taken.new)
                    .map_or(taken.at_s, |here| taken.at_s.max(*here));
                taken.new == peer && now_s < since.saturating_add(crate::handover::BETWEEN_S)
            }) {
                return Err("this key was handed over to within a day: later".to_owned());
            }
            Ok((text, handover, held))
        });
        let mut entry = json!({
            "at_ms": now_ms(),
            "peer": name,
            "id": peer.to_string(),
            "method": "mesh.handover",
            "pane": null,
        });
        match checked {
            Err(why) => {
                entry["status"] = format!("refused: {why}").into();
                self.audited(entry);
                refused(why)
            }
            Ok((text, handover, held)) => {
                if !held {
                    self.here.trust.handovers.push(text);
                    self.keep_trust();
                    self.handed_here.insert(handover.new, now_ms() / 1000);
                    self.handed.push(handover.clone());
                    let _ = self.rebuild();
                }
                entry["status"] = format!("handed over to {}", handover.new).into();
                self.audited(entry);
                Response {
                    ok: true,
                    result: json!({ "name": name, "new": handover.new.to_string() }).to_string(),
                }
            }
        }
    }

    /// This node's own key handed over ([`Ask::Rotate`]): with `text`, from
    /// now on (to every peer now, and each as it connects); either way,
    /// how far it has got.
    fn rotate(&mut self, text: Option<String>) -> Answer {
        if let Some(text) = text {
            let handover = crate::handover::check(&text)?;
            let me = self.id();
            if handover.old != me {
                return Err(format!(
                    "a handover from {}, and this node runs {me}: restarted on the new key already?",
                    handover.old
                ));
            }
            // One handover a run: peers that took one know this key no
            // more, so a second (two rotations at once) would leave them
            // on a key the node never gets.
            if let Some(was) = self.handing.as_ref().filter(|was| was.new != handover.new) {
                return Err(format!(
                    "a handover to {} is under way: restart the node to finish it (imux mesh stop; imux mesh start)",
                    was.new
                ));
            }
            if self.handing.is_none() {
                self.handing = Some(Handing {
                    text: text.trim().to_owned(),
                    new: handover.new,
                    took: std::collections::BTreeSet::new(),
                    refused: BTreeMap::new(),
                    asking: HashSet::new(),
                });
            }
            let names: Vec<String> = self.config.peers.keys().cloned().collect();
            for name in names {
                self.hand_to(&name);
            }
        }
        let handing = self
            .handing
            .as_ref()
            .ok_or("no handover under way: imux mesh key rotate")?;
        let waiting: Vec<&String> = self
            .config
            .peers
            .keys()
            .filter(|name| !handing.took.contains(*name) && !handing.refused.contains_key(*name))
            .collect();
        Ok(json!({
            "new": handing.new.to_string(),
            "took": handing.took,
            "refused": handing.refused,
            "waiting": waiting,
        }))
    }

    /// The handover under way given to peer `name`, unless it took it or
    /// is being asked.
    fn hand_to(&mut self, name: &str) {
        let Some(handing) = self.handing.as_mut() else {
            return;
        };
        if handing.took.contains(name) || !handing.asking.insert(name.to_owned()) {
            return;
        }
        let params = json!({ "text": handing.text });
        let (reply, answer) = oneshot::channel();
        self.send(name, request("mesh.handover", &params, None), reply);
        let name = name.to_owned();
        self.handing_answers.push(Box::pin(async move {
            let answer = match tokio::time::timeout(PEER_WAIT, answer).await {
                Ok(Ok(answer)) => answer,
                Ok(Err(_)) => Err("no answer".to_owned()),
                Err(_) => Err("not reached".to_owned()),
            };
            (name, answer)
        }));
    }

    /// Peer `name`'s answer to the handover: took it, or why not (asked
    /// again when it next connects).
    fn handed_to(&mut self, name: String, answer: Answer) {
        let Some(handing) = self.handing.as_mut() else {
            return;
        };
        handing.asking.remove(&name);
        match answer {
            Ok(_) => {
                handing.refused.remove(&name);
                handing.took.insert(name);
            }
            Err(why) => {
                handing.refused.insert(name, why);
            }
        }
    }

    /// The revocations held told, all of them, for the extension to keep
    /// (the state folder, and the store): never dropped ([`Node::keep`]).
    fn keep_trust(&mut self) {
        let trust = self.here.trust.clone();
        self.keep(Local::Trust(trust));
    }

    fn audited(&mut self, entry: Value) {
        self.audit.write(&entry);
        self.keep(Local::Audited(entry));
    }

    /// `peer` refused, `entry` saying why: written each time for a peer
    /// let in, but a stranger's (none the guard knows, as any key may
    /// be on a node of `[ca]`) a line a while, as its refused
    /// certificate is, so calls sent in a loop never push the audit
    /// that counts off the disk.
    fn audited_refusal(&mut self, peer: PeerId, mut entry: Value) {
        if self.guard.name(&peer).is_some() {
            self.audited(entry);
            return;
        }
        // Its calls a line a while of their own: never hushing the
        // line that says it was let in or not.
        let Some(unwritten) = self.audit.refusal(peer, "call") else {
            return;
        };
        if unwritten > 0
            && let Some(status) = entry.get("status").and_then(Value::as_str)
        {
            entry["status"] = format!("{status} ({unwritten} refusals before not written)").into();
        }
        self.audited(entry);
    }

    /// Tells the session `message`, a record to keep (the revocations, an
    /// audit entry), never waiting and never dropping it: what a full
    /// queue has no room for waits here, in order, and goes as room comes
    /// ([`Node::told_kept`], each tick and before each told after). Only
    /// the newest revocations wait: each is all of them.
    fn keep(&mut self, message: Local) {
        self.told_kept();
        if self.unsent.is_empty() {
            match self.local.try_send(message) {
                Ok(()) | Err(mpsc::error::TrySendError::Closed(_)) => return,
                Err(mpsc::error::TrySendError::Full(message)) => {
                    self.unsent.push_back(message);
                    return;
                }
            }
        }
        if matches!(message, Local::Trust(_)) {
            self.unsent
                .retain(|unsent| !matches!(unsent, Local::Trust(_)));
        }
        self.unsent.push_back(message);
    }

    /// The records waiting for room ([`Node::keep`]) sent, as many as
    /// there is room for.
    fn told_kept(&mut self) {
        while let Some(message) = self.unsent.pop_front() {
            match self.local.try_send(message) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    self.unsent.clear();
                    return;
                }
                Err(mpsc::error::TrySendError::Full(message)) => {
                    self.unsent.push_front(message);
                    return;
                }
            }
        }
    }

    /// Tells the session `message`, never waiting (the swarm's loop runs
    /// on): whether it was taken. What may be lost (a peer's state, who
    /// typed, an event): what a full queue drops is counted and said, at
    /// most every ten seconds, never dropped unsaid. A record to keep
    /// goes by [`Node::keep`].
    fn tell(&mut self, message: Local) -> bool {
        self.told_kept();
        if self.unsent.is_empty() && self.local.try_send(message).is_ok() {
            return true;
        }
        self.dropped += 1;
        if self
            .dropped_said
            .is_none_or(|at| at.elapsed() >= Duration::from_secs(10))
        {
            eprintln!(
                "imux mesh: {} messages for the session dropped: it is not keeping up",
                self.dropped
            );
            self.dropped = 0;
            self.dropped_said = Some(Instant::now());
        }
        false
    }

    fn ask(&mut self, ask: Ask) {
        match ask {
            Ask::Call {
                node,
                method,
                params,
                role,
                reply,
            } => self.send(&node, request(&method, &params, role), reply),
            Ask::Raw {
                node,
                request,
                reply,
            } => self.send(&node, request, reply),
            Ask::Closed { pane } => self.guard.closed(pane),
            // Taken in the loop, which ends at it.
            Ask::Stop { reply } => {
                let _ = reply.send(());
            }
            Ask::Leave { reply } => {
                let peers: Vec<PeerId> = self.net.connected();
                for peer in peers {
                    self.net.disconnect(peer);
                }
                self.leaving = Some((reply, Instant::now()));
                self.left();
            }
            Ask::Open {
                node,
                kind,
                params,
                reply,
            } => {
                let protocol = match kind.as_str() {
                    "channel" => wire::CHANNEL,
                    "run" => wire::RUN,
                    "file" => wire::FILE,
                    "forward" | "forward.listen" | "forward.take" => wire::FORWARD,
                    kind => wire::stream_protocol(kind).unwrap_or(wire::STREAM),
                };
                // Watching a pane is a look: among the peer's reads
                // there. Typing, a channel and a run act.
                let role = matches!(kind.as_str(), "output" | "events").then_some(Role::Viewer);
                let header = request(&kind, &params, role);
                self.open(node, protocol, header, reply);
            }
            Ask::Publish { topic, data, reply } => {
                let _ = reply.send(self.publish(&topic, &data));
            }
            Ask::Revoke { peer, why, reply } => {
                let _ = reply.send(self.revoke_asked(&peer, &why));
            }
            Ask::Trust { trust } => self.take_trust(trust),
            Ask::Revocations { text, reply } => {
                let taken = self.take_revocations(&text, Keep::Yes);
                if taken.as_ref().is_ok_and(|taken| taken["taken"] == true) {
                    let _ = self.publish("revocations", &Value::String(text));
                }
                let _ = reply.send(taken);
            }
            Ask::Reload { config, reply } => {
                let _ = reply.send(self.reload(*config));
            }
            Ask::Channels { reply } => {
                let _ = reply.send(bridged(&self.config));
            }
            Ask::Invite {
                name,
                role,
                minutes,
                reply,
            } => {
                let _ = reply.send(self.invite(name, role, minutes));
            }
            Ask::Enroll {
                grants,
                hours,
                reply,
            } => {
                let _ = reply.send(self.enroll(grants, hours));
            }
            Ask::Peers { reply } => {
                let _ = reply.send(self.peers_said());
            }
            Ask::Transfers { reply } => {
                let _ = reply.send(self.going.said());
            }
            Ask::Rotate { text, reply } => {
                let _ = reply.send(self.rotate(text));
            }
        }
    }

    /// Opens a stream of `protocol` on `node`, saying `header` first, for
    /// `reply`: a stream of its own in the connection (over QUIC, flow
    /// controlled apart from every other).
    fn open(
        &mut self,
        node: String,
        protocol: &'static str,
        header: Request,
        reply: oneshot::Sender<Result<Stream, String>>,
    ) {
        let Some((_, peer)) = self.config.peer(&node) else {
            let _ = reply.send(Err(format!("{node}: no such peer in mesh.toml")));
            return;
        };
        let (peer, mut streams) = (peer.id, self.net.opener());
        self.reach(
            peer,
            Box::new(move |_: &mut Self| {
                tokio::spawn(async move {
                    let opened = async {
                        // A stream the peer dropped before its header was
                        // read (more came at once than its backlog holds:
                        // [`accept_streams`]) did nothing there: opened
                        // again. Nor did one whose answer never came: a
                        // run's program starts only once its answer is
                        // read here ([`wire::GO`]), and a stream of a
                        // pane's starts nothing.
                        let mut tries = 0;
                        let (stream, answer) = loop {
                            tries += 1;
                            let mut stream = streams
                                .open(peer, protocol)
                                .await
                                .map_err(|err| format!("{node}: {err}"))?;
                            let answered = async {
                                wire::send(&mut stream, &header).await?;
                                wire::receive::<_, Response>(&mut stream, wire::MOST_REQUEST).await
                            };
                            match answered.await {
                                Ok(answer) => break (stream, answer),
                                Err(_) if tries < OPEN_TRIES => {
                                    tokio::time::sleep(Duration::from_millis(50 * tries)).await;
                                }
                                Err(err) => return Err(format!("{node}: {err}")),
                            }
                        };
                        if answer.ok {
                            Ok(stream)
                        } else {
                            Err(answer.result)
                        }
                    };
                    let _ = reply.send(
                        within(PEER_WAIT, &node, opened)
                            .await
                            .and_then(|opened| opened),
                    );
                });
            }),
        );
    }

    /// Sends `request` to `node`, its answer to `reply`.
    fn send(&mut self, node: &str, request: Request, reply: oneshot::Sender<Answer>) {
        let Some((_, peer)) = self.config.peer(node) else {
            let _ = reply.send(Err(format!("{node}: no such peer in mesh.toml")));
            return;
        };
        let peer = peer.id;
        self.reach(
            peer,
            Box::new(move |node: &mut Self| {
                let id = node.net.call(peer, request);
                node.waiting.insert(id, reply);
            }),
        );
    }

    /// Does `then` once `peer` can be dialled: at once when it is
    /// connected, has an address in mesh.toml, or there is no one to ask;
    /// else after looking it up through the bootstrap nodes.
    fn reach(&mut self, peer: PeerId, then: Pending) {
        // Its mesh.toml addresses, again: the swarm forgets an address
        // a dial to failed, and a peer down once would be dialled at
        // none ever again.
        let addrs: Vec<crate::addr::Addr> = self
            .config
            .peers
            .values()
            .filter(|known| known.id == peer)
            .flat_map(|known| known.addrs.iter().cloned())
            .collect();
        for addr in &addrs {
            self.net.add_address(peer, addr);
        }
        let known =
            self.net.is_connected(&peer) || self.config.bootstrap.is_empty() || !addrs.is_empty();
        if known {
            self.present(peer, then);
            return;
        }
        let Some(swarm) = self.net.swarm() else {
            // No one to ask, over WireGuard, yet.
            self.present(peer, then);
            return;
        };
        let queue = self.queued.entry(peer).or_default();
        queue.push(Box::new(move |node: &mut Self| node.present(peer, then)));
        if queue.len() == 1 {
            let query = swarm
                .behaviour_mut()
                .kad
                .get_closest_peers(libp2p::PeerId::from(peer));
            self.lookups.insert(query, peer);
        }
    }

    /// Does `then` once this node's chain was presented to `peer` (at
    /// once when it has none, or did already).
    fn present(&mut self, peer: PeerId, then: Pending) {
        let chain = self.own_chain();
        if chain.is_empty() {
            return then(self);
        }
        match self.presented.get_mut(&peer) {
            Some(None) => then(self),
            Some(Some(waiting)) => waiting.push(then),
            None => {
                let text: String = chain.iter().map(|cert| cert.to_text() + "\n").collect();
                let id = self
                    .net
                    .call(peer, request("mesh.cert", &Value::String(text), None));
                self.presenting.insert(id, peer);
                self.presented.insert(peer, Some(vec![then]));
            }
        }
    }

    /// A chain presented was answered (or failed): the other node's own
    /// chain taken, and what waited done.
    fn presented(&mut self, peer: PeerId, answer: Result<String, String>) {
        let stale = self.stale.remove(&peer);
        let done = answer.is_ok();
        if let Ok(theirs) = answer
            && !theirs.is_empty()
        {
            // Both ways: it may call back.
            let _ = self.admit(peer, &theirs);
        }
        // Failed (the peer not reached, gone under it), or an old chain
        // taken (renewed meanwhile): presented again, never taken as done.
        let waiting = if done && !stale {
            self.presented.insert(peer, None)
        } else {
            self.presented.remove(&peer)
        }
        .flatten()
        .unwrap_or_default();
        if done && stale {
            // What waited goes once the new chain is taken.
            for then in waiting {
                self.present(peer, then);
            }
            return;
        }
        for then in waiting {
            then(self);
        }
    }

    /// This node's chain changed (renewed, its session certificate too):
    /// what waits on a chain under way kept, to go once the new one is
    /// taken, and the new one presented at once to every peer connected
    /// that took the old one: a peer that never calls this node would
    /// otherwise hold it until it ends, and let this node go then.
    fn present_afresh(&mut self) {
        let mut taken = Vec::new();
        for (peer, waiting) in &self.presented {
            if waiting.is_some() {
                self.stale.insert(*peer);
            } else {
                taken.push(*peer);
            }
        }
        for peer in taken {
            self.presented.remove(&peer);
            if self.net.is_connected(&peer) {
                self.present(peer, Box::new(|_| ()));
            }
        }
    }

    /// `peer`'s chain `text` checked against `[ca]` as it is now: what it
    /// grants, the peer it makes (its role at most `most`), and its
    /// certificates' serials.
    fn checked(
        &self,
        peer: PeerId,
        text: &str,
    ) -> Result<(crate::cert::Grant, crate::config::Peer, Chain), String> {
        let ca = self
            .config
            .ca
            .as_ref()
            .ok_or("this node takes no certificates")?;
        let chain = crate::cert::chain_from_text(text)?;
        let (gate, crl) = (&self.gate, &self.crl);
        let grant =
            crate::cert::check(&chain, &ca.root, &peer, now_ms() / 1000, &|serial, key| {
                gate.bars(key) || crl.revokes(serial, key)
            })?;
        let bodies: Vec<_> = chain.iter().filter_map(|cert| cert.body().ok()).collect();
        let held = Chain {
            keys: bodies
                .iter()
                .filter_map(|body| {
                    crate::identity::PublicKey::try_decode_protobuf(&body.key)
                        .ok()
                        .map(|key| key.to_peer_id())
                })
                .collect(),
            serials: bodies.into_iter().map(|body| body.serial).collect(),
        };
        if !grant.tags.is_empty() && !grant.tags.iter().any(|tag| ca.tags.contains(tag)) {
            return Err(format!(
                "{}: its certificate is not for this node's tags",
                grant.name
            ));
        }
        let role = grant.role.min(ca.most);
        let nonempty = |list: &Vec<String>| (!list.is_empty()).then(|| list.clone());
        let admitted = crate::config::Peer {
            id: peer,
            role,
            addrs: Vec::new(),
            rate: crate::config::RATE,
            burst: crate::config::BURST,
            reads: crate::config::RATE * crate::config::READS,
            reads_burst: crate::config::BURST * crate::config::READS,
            sessions: nonempty(&grant.sessions),
            open: nonempty(&grant.open),
            typing: crate::config::TYPING,
            publish: grant.publish.clone(),
            channels: Vec::new(),
            tags: grant.tags.clone(),
            until: Some(grant.until),
        };
        Ok((grant, admitted, held))
    }

    /// Admitted peer `peer` let go: its grant, its chain's serials and the
    /// chain it presented, together (the one way an admission ends). The
    /// name it was admitted by, when it was. A bar stands ([`Node::bar`]):
    /// forgetting a chain never lets its peer back.
    fn forget(&mut self, peer: PeerId) -> Option<String> {
        self.chains.remove(&peer);
        self.proofs.remove(&peer);
        self.admitted.remove(&peer).map(|(name, _)| name)
    }

    /// Every admitted peer's chain checked again against `[ca]` as it is
    /// now (after a reload): each kept with its grant as the new `[ca]`
    /// caps it, or let go (by the next rebuild) when it no longer checks
    /// out.
    fn recheck(&mut self) {
        let peers: Vec<PeerId> = self.admitted.keys().copied().collect();
        for peer in peers {
            let checked = match self.proofs.get(&peer) {
                Some(text) => self.checked(peer, text),
                None => Err("its chain is not held".to_owned()),
            };
            match checked {
                Ok((grant, admitted, chain)) => {
                    self.admitted.insert(peer, (grant.name, admitted));
                    self.chains.insert(peer, chain);
                }
                Err(why) => {
                    let name = self.forget(peer).unwrap_or_else(|| "?".to_owned());
                    self.audited(json!({
                        "at_ms": now_ms(),
                        "peer": name,
                        "id": peer.to_string(),
                        "method": "admit",
                        "pane": null,
                        "status": format!("let go at a reload: {why}"),
                    }));
                }
            }
        }
    }

    /// `peer`'s chain `text`, checked: when it checks out, the peer is
    /// allowed with what the certificate grants (at most `[ca] most`),
    /// under the certificate's name; its name.
    fn admit(&mut self, peer: PeerId, text: &str) -> Result<String, String> {
        let (grant, admitted, chain) = self.checked(peer, text)?;
        // The same chain again, checked again (time, revocations): let in
        // as it was, never rebuilt nor written each time it is sent.
        if self.proofs.get(&peer).is_some_and(|held| held == text)
            && self.admitted.contains_key(&peer)
        {
            return Ok(self.config.name_of(&peer).unwrap_or("?").to_owned());
        }
        let role = admitted.role;
        self.admitted.insert(peer, (grant.name.clone(), admitted));
        self.chains.insert(peer, chain);
        self.proofs.insert(peer, text.to_owned());
        // Its own admission: its grant changed (narrowed by the
        // certificate, or widened) by its own word, not closed under the
        // call it is presenting for.
        let _ = self.rebuild_admitting(Some(peer));
        let name = self.config.name_of(&peer).unwrap_or("?").to_owned();
        self.net.allow(peer);
        self.audited(json!({
            "at_ms": now_ms(),
            "peer": name,
            "id": peer.to_string(),
            "method": "admit",
            "pane": null,
            "status": format!(
                "ok: certificate {} as {}",
                grant.serial,
                role.map_or("none", Role::name)
            ),
        }));
        // Connected before it was admitted, so never told: told now, as
        // a peer of the file is as it connects.
        if !self.told_connected.contains_key(&peer) {
            let addr = self
                .remotes
                .get(&peer)
                .and_then(|remotes| remotes.values().next())
                .cloned();
            if let Some(addr) = addr {
                self.told_peer(peer, Some(&addr));
            }
        }
        Ok(name)
    }

    /// Where `peer` listens, as it told last: its addresses in the
    /// routing table replaced by these (at most [`MOST_HEARD`], chosen by
    /// [`heard_kept`]), so a peer telling new ones again and again never
    /// grows its entry (each lookup's answer carries it). None told: those
    /// held kept.
    fn listens_at(&mut self, peer: PeerId, addrs: Vec<Multiaddr>) {
        // As the routing table holds them: ending in the peer's ID.
        let p2p = |addrs: Vec<Multiaddr>| -> Vec<Multiaddr> {
            addrs
                .into_iter()
                .filter_map(|addr| addr.with_p2p(peer.into()).ok())
                .collect()
        };
        let addrs = p2p(addrs);
        if addrs.is_empty() {
            return;
        }
        let from = p2p(self
            .remotes
            .get(&peer)
            .map(|remotes| remotes.values().cloned().collect())
            .unwrap_or_default());
        let Some(swarm) = self.net.swarm() else {
            return;
        };
        let kad = &mut swarm.behaviour_mut().kad;
        let held: Vec<Multiaddr> = kad
            .kbucket(libp2p::PeerId::from(peer))
            .and_then(|bucket| {
                bucket
                    .iter()
                    .find(|entry| *entry.node.key.preimage() == peer.into())
                    .map(|entry| entry.node.value.iter().cloned().collect())
            })
            .unwrap_or_default();
        let addrs = heard_kept(addrs, &from, &held);
        // The new added first: the entry never empties (and goes) on the
        // way.
        for addr in &addrs {
            kad.add_address(&peer.into(), addr.clone());
        }
        for addr in held.iter().filter(|addr| !addrs.contains(addr)) {
            kad.remove_address(&peer.into(), addr);
        }
    }

    /// Asks the relays that went (restarted, out of reach for a while, not
    /// there yet as this node started) for their places again.
    fn reserve_again(&mut self) {
        let Some(swarm) = self.net.swarm() else {
            return;
        };
        let now = Instant::now();
        for held in &mut self.reservations {
            if held.listener.is_some() || held.again > now || self.gate.bars(&held.relay) {
                continue;
            }
            match swarm.listen_on(held.circuit.clone()) {
                Ok(listener) => held.listener = Some(listener),
                Err(_) => held.lost(),
            }
        }
    }

    /// Peers that did not present a chain in time: closed.
    fn drop_unproven(&mut self) {
        if !self.gate.certified() {
            return;
        }
        // `[ca]` taken away by a reload: the node still takes strangers'
        // connections until it restarts, and gives them the default time.
        let wait = self.config.ca.as_ref().map_or(DEFAULT_WAIT, |ca| ca.wait);
        let late: Vec<PeerId> = self
            .unproven
            .iter()
            .filter(|(_, since)| since.elapsed() >= wait)
            .map(|(peer, _)| *peer)
            .collect();
        for peer in late {
            self.unproven.remove(&peer);
            self.net.disconnect(peer);
            // A stranger coming back and back is a line a while, not one
            // each time.
            let Some(unwritten) = self.audit.refusal(peer, "admit") else {
                continue;
            };
            let status = match unwritten {
                0 => "refused: no certificate in time".to_owned(),
                more => {
                    format!("refused: no certificate in time ({more} refusals before not written)")
                }
            };
            self.audited(json!({
                "at_ms": now_ms(),
                "peer": "?",
                "id": peer.to_string(),
                "method": "admit",
                "pane": null,
                "status": status,
            }));
        }
    }

    /// A lookup ended (or found its peer): its addresses kept, what
    /// waited for it done (failing to dial, when it was not found).
    fn found(&mut self, query: kad::QueryId, result: kad::GetClosestPeersResult, last: bool) {
        let Some(&peer) = self.lookups.get(&query) else {
            return;
        };
        let peers = match result {
            Ok(ok) => ok.peers,
            Err(kad::GetClosestPeersError::Timeout { peers, .. }) => peers,
        };
        let addrs: Vec<Multiaddr> = peers
            .into_iter()
            .filter(|info| info.peer_id == peer.into())
            .flat_map(|info| info.addrs)
            .collect();
        if addrs.is_empty() && !last {
            return;
        }
        self.lookups.remove(&query);
        if let Some(swarm) = self.net.swarm() {
            for addr in addrs {
                swarm.add_peer_address(peer.into(), addr);
            }
        }
        for then in self.queued.remove(&peer).unwrap_or_default() {
            then(self);
        }
    }

    fn event(&mut self, event: SwarmEvent<BehaviourEvent>) {
        let event = match event {
            SwarmEvent::Behaviour(BehaviourEvent::Calls(event)) => event,
            SwarmEvent::Behaviour(BehaviourEvent::Identify(identify::Event::Received {
                peer_id,
                info,
                ..
            })) => {
                // Only a peer it lets in is put in the routing table (and
                // so given to others' lookups): a stranger's identify is
                // held shut until it is ([`Gated`]); checked here too.
                if self.gate.lets_in(&peer_id.into()) {
                    self.listens_at(peer_id.into(), info.listen_addrs);
                }
                return;
            }
            SwarmEvent::Behaviour(BehaviourEvent::Events(gossipsub::Event::Message {
                propagation_source,
                message_id,
                message,
            })) => {
                let heard = Heard {
                    author: message.source.map(PeerId::from),
                    data: message.data,
                    way: HeardBy::Libp2p(message_id, message.topic),
                };
                self.heard(propagation_source.into(), heard);
                return;
            }
            SwarmEvent::Behaviour(BehaviourEvent::Mdns(mdns::Event::Discovered(found))) => {
                // Only peers it allows: the LAN's others are no one.
                let peers = &self.config.peers;
                let known = |id: PeerId| peers.values().any(|peer| peer.id == id);
                if let Some(swarm) = self.net.swarm() {
                    for (peer, addr) in found.into_iter().filter(|(peer, _)| known((*peer).into()))
                    {
                        swarm.add_peer_address(peer, addr.clone());
                        swarm.behaviour_mut().kad.add_address(&peer, addr);
                    }
                }
                return;
            }
            SwarmEvent::Behaviour(BehaviourEvent::Kad(kad::Event::OutboundQueryProgressed {
                id,
                result: kad::QueryResult::GetClosestPeers(result),
                step,
                ..
            })) => {
                self.found(id, result, step.last);
                return;
            }
            SwarmEvent::ConnectionEstablished {
                peer_id,
                connection_id,
                endpoint,
                ..
            } => {
                let at = endpoint.get_remote_address();
                self.arrived(peer_id.into(), LinkId::Libp2p(connection_id), at);
                return;
            }
            SwarmEvent::NewListenAddr {
                listener_id,
                address,
            } => {
                // An address of its own come up since it started (another
                // interface of a wildcard): a relay tells its clients.
                if self.config.relay
                    && self.listeners.contains(&listener_id)
                    && let Some(swarm) = self.net.swarm()
                {
                    swarm.add_external_address(address);
                }
                // Or a relay gave it its place.
                let held = |held: &&mut Reservation| held.listener == Some(listener_id);
                if let Some(held) = self.reservations.iter_mut().find(held) {
                    held.tries = 0;
                }
                return;
            }
            SwarmEvent::ListenerClosed { listener_id, .. } => {
                lost(&mut self.reservations, listener_id);
                return;
            }
            SwarmEvent::ConnectionClosed {
                peer_id,
                connection_id,
                num_established,
                ..
            } => {
                let last = num_established == 0;
                self.departed(peer_id.into(), LinkId::Libp2p(connection_id), last);
                return;
            }
            _ => return,
        };
        self.call_event(event);
    }

    /// A connection to `peer` is gone: its `last`, or not.
    fn departed(&mut self, peer: PeerId, id: LinkId, last: bool) {
        if let Some(remotes) = self.remotes.get_mut(&peer) {
            remotes.remove(&id);
        }
        if !last {
            return;
        }
        self.remotes.remove(&peer);
        self.connected(peer, false);
        self.told_peer(peer, None);
        self.left();
    }

    /// A connection to `peer`, `at` there, is up.
    fn arrived(&mut self, peer: PeerId, id: LinkId, at: &Multiaddr) {
        self.remotes.entry(peer).or_default().insert(id, at.clone());
        self.connected(peer, true);
        self.told_peer(peer, Some(at));
        // Known by its chain alone, it shows it as they connect, not only
        // before a call: to its issuer, which can then call it first, and
        // to its relays and bootstrap nodes, which it never calls and
        // which give a stranger nothing.
        let config = &self.config;
        let shown = config.ca.as_ref().and_then(|ca| ca.issuer) == Some(peer)
            || config.relays.iter().any(|(relay, _)| *relay == peer)
            || config.bootstrap.iter().any(|(node, _)| *node == peer);
        if shown && !self.presented.contains_key(&peer) {
            self.present(peer, Box::new(|_: &mut Self| {}));
        }
    }

    /// An event of the calls between nodes: a request, an answer, a
    /// failure.
    fn call_event(&mut self, event: request_response::Event<Request, Response>) {
        match event {
            request_response::Event::Message {
                peer,
                message:
                    request_response::Message::Request {
                        request, channel, ..
                    },
                ..
            } => self.request(peer.into(), &request, AnswerTo::Libp2p(channel)),
            request_response::Event::Message {
                message:
                    request_response::Message::Response {
                        request_id,
                        response,
                    },
                ..
            } => self.call_answered(CallId::Libp2p(request_id), Ok(response)),
            request_response::Event::OutboundFailure {
                peer,
                request_id,
                error,
                ..
            } => {
                let name = self.config.name_of(&peer.into()).unwrap_or("the peer");
                let why = format!("{name}: {error}");
                self.call_answered(CallId::Libp2p(request_id), Err(why));
            }
            _ => {}
        }
    }

    /// A call of this node's was answered, or why it was not.
    fn call_answered(&mut self, call: CallId, answer: Result<Response, String>) {
        if let Some(peer) = self.presenting.remove(&call) {
            // Refused (a node of no `[ca]`, another CA's): heard, and done
            // with until this chain changes; presented again on every call,
            // it would be refused again, a round trip each time.
            let theirs = answer.and_then(|response| {
                if response.ok {
                    serde_json::from_str::<String>(&response.result).map_err(|err| err.to_string())
                } else {
                    Ok(String::new())
                }
            });
            self.presented(peer, theirs);
        } else if let Some(reply) = self.waiting.remove(&call) {
            let answer = answer.and_then(|response| {
                if response.ok {
                    serde_json::from_str(&response.result)
                        .map_err(|err| format!("the answer: {err}"))
                } else {
                    Err(response.result)
                }
            });
            let _ = reply.send(answer);
        }
    }

    /// Publishes `data` on mesh topic `topic`.
    fn publish(&mut self, topic: &str, data: &Value) -> Result<(), String> {
        // Its time signed with it: a copy sent again later is stale.
        let payload = json!({ "topic": topic, "data": data, "at_ms": now_ms() }).to_string();
        self.net
            .publish(topic, payload)
            .map_err(|err| format!("{topic}: {err}"))
    }

    /// An event heard: taken (and passed on) when its author, proved by
    /// its signature, may publish its topic here; else dropped, counting
    /// against the peer that sent it.
    fn heard(&mut self, from: PeerId, heard: Heard) {
        let author = heard.author;
        let name = author
            .and_then(|author| self.config.name_of(&author).map(str::to_owned))
            .unwrap_or_else(|| author.map_or_else(|| "?".to_owned(), |author| author.to_string()));
        let payload: Value = serde_json::from_slice(&heard.data).unwrap_or(Value::Null);
        let topic = payload["topic"].as_str().unwrap_or_default().to_owned();
        // Over WireGuard each node that connects tells the lists it holds:
        // one that adds nothing here goes no further, and is not news.
        let mut new = true;
        let judged = (|| {
            let author = author.ok_or("unsigned")?;
            if self.barred(&author) {
                return Err("its author is revoked".to_owned());
            }
            if !heard.way.is_for(&topic) {
                return Err("its topic is not the one it was sent on".to_owned());
            }
            if topic == "revocations" {
                // The CA's signature makes it, whoever published it: a
                // node that never admitted the admin's laptop that sent
                // it still takes it, and passes it on.
                let text = payload["data"].as_str().unwrap_or_default();
                let ca = self
                    .config
                    .ca
                    .as_ref()
                    .ok_or("this node takes no certificates")?;
                // Checked once, here: what is taken below is this list.
                let list = crate::cert::check_revocations(text, &ca.root)?;
                if self.signer_revoked(&list) {
                    return Err("its CA is revoked".to_owned());
                }
                new = self.adds(&list) || heard.way.is_libp2p();
                return Ok((author, Some(list)));
            }
            let peer = self
                .config
                .peers
                .values()
                .find(|peer| peer.id == author)
                .ok_or("its author is not allowed here")?;
            // Made within MOST_AGE, as a call is: one kept and sent again
            // later (by any peer passing gossip on) is refused, as gossip
            // forgets what it has seen after twice that.
            let at_ms = payload["at_ms"].as_u64().ok_or("it says no time")?;
            crate::guard::fresh(at_ms, now_ms())?;
            // A topic, not a pattern nor nothing: what the session takes.
            if topic.is_empty() || topic.contains('*') {
                return Err(format!("{topic:?} is no topic"));
            }
            if !peer.may_publish(&topic) {
                return Err(format!("its author may not publish {topic} here"));
            }
            Ok((author, None))
        })();
        let mut entry = json!({
            "at_ms": now_ms(),
            "peer": name,
            "id": author.map(|author| author.to_string()),
            "method": format!("event {}", said_topic(&topic)),
            "pane": null,
            "status": judged.as_ref().map_or_else(|why| format!("refused: {}", said_topic(why)), |_| "ok".to_owned()),
        });
        let mine = heard.way.is_libp2p()
            || topic == "revocations"
            || topic == "revoke"
            || self.config.subscribe.contains(&topic);
        self.net.judged(heard.way, from, judged.is_ok() && new);
        // Passed on for the others alone, or known already.
        if !mine || !new {
            return;
        }
        let Ok((author, revocations)) = judged else {
            // A line a while for each author's refused events: a flood of
            // them never pushes the audit that counts off the disk.
            // (Unsigned, none: Strict validation drops those before.)
            let Some(unwritten) = author.and_then(|author| self.audit.refusal(author, "event"))
            else {
                return;
            };
            if unwritten > 0
                && let Some(status) = entry.get("status").and_then(Value::as_str)
            {
                entry["status"] =
                    format!("{status} ({unwritten} refusals before not written)").into();
            }
            self.audited(entry);
            return;
        };
        if let Some(list) = revocations {
            self.audited(entry);
            let text = payload["data"].as_str().unwrap_or_default().to_owned();
            self.take_checked_revocations(list, &text, Keep::Yes);
            return;
        }
        if topic == "revoke" {
            self.audited(entry);
            self.told_to_revoke(&name, &payload["data"]);
            return;
        }
        // Audited as it came to be: delivered, or dropped.
        if !self.tell(Local::Event {
            topic,
            data: json!({ "from": name, "id": author.to_string(), "data": payload["data"] }),
        }) {
            entry["status"] = "dropped: the session is not keeping up".into();
        }
        self.audited(entry);
    }

    /// Peer `name`, which may, says to revoke a key.
    fn told_to_revoke(&mut self, name: &str, data: &Value) {
        if let Some(revoked) = data["id"]
            .as_str()
            .and_then(|id| id.parse::<PeerId>().ok())
            .filter(|revoked| *revoked != self.id())
            .filter(|revoked| !self.is_ca_key(revoked))
        {
            let why = data["why"].as_str().unwrap_or_default();
            self.revoke(revoked, &format!("revoked by {name}: {why}"));
        }
    }

    /// The CA's revocation list `text`: taken when it checks out and is
    /// newer than the one held (and kept); every admitted peer it
    /// revokes, by key or by any certificate of its chain, closed.
    /// [`Self::take_revocations`] where nobody waits on the answer: a
    /// list refused (its signature, its time) is told on stderr, never
    /// dropped unseen, since a node holding no list lets revoked peers in.
    fn take_revocations_told(&mut self, text: &str, whose: &str, keep: Keep) {
        if let Err(err) = self.take_revocations(text, keep) {
            eprintln!("imux mesh: revocation list ({whose}) refused: {err}");
        }
    }

    fn take_revocations(&mut self, text: &str, keep: Keep) -> Result<Value, String> {
        let ca = self
            .config
            .ca
            .as_ref()
            .ok_or("this node takes no certificates")?;
        let list = crate::cert::check_revocations(text, &ca.root)?;
        if self.signer_revoked(&list) {
            return Err("its CA is revoked".to_owned());
        }
        Ok(self.take_checked_revocations(list, text, keep))
    }

    /// Whether `list` revokes anything the lists held do not.
    fn adds(&self, list: &crate::cert::Revocations) -> bool {
        list.serials
            .iter()
            .any(|serial| !self.crl.serials.contains(serial))
            || list.keys.iter().any(|key| !self.crl.keys.contains(key))
    }

    /// Whether the CA that signed `list` is revoked here (its certificate
    /// or its key): a CA's key lost and the CA revoked, what it signs
    /// after is no one's word.
    fn signer_revoked(&self, list: &crate::cert::Revocations) -> bool {
        list.signer
            .as_ref()
            .is_some_and(|(serial, key)| self.gate.bars(key) || self.crl.revokes(serial, key))
    }

    /// Revocation list `list`, checked already (its signature, its time),
    /// read from `text`: what it revokes added to what is held. Lists
    /// only add: a later one leaving out an entry lets no one in again
    /// (the CA carries its entries forward; a node never takes its word
    /// that an entry is gone). Taken when it adds something; each list
    /// taken kept, after those before it, so the whole is read again at
    /// the next start.
    fn take_checked_revocations(
        &mut self,
        list: crate::cert::Revocations,
        text: &str,
        keep: Keep,
    ) -> Value {
        if !self.adds(&list) {
            return json!({ "taken": false, "why": "it revokes nothing more than the lists held" });
        }
        self.crl.issued = self.crl.issued.max(list.issued);
        self.crl.serials.extend(list.serials);
        for key in list.keys {
            self.crl.keys.insert(key);
            self.bar(key);
        }
        // A peer holding a certificate it revokes, or one a revoked key
        // signed (a session of a node revoked), barred by key, for good:
        // its chain forgotten (below) or replaced never lets it back.
        let crl = &self.crl;
        let held: Vec<PeerId> = self
            .chains
            .iter()
            .filter(|(_, chain)| {
                chain
                    .serials
                    .iter()
                    .any(|serial| crl.serials.contains(serial))
                    || chain.keys.iter().any(|key| crl.keys.contains(key))
            })
            .map(|(peer, _)| *peer)
            .collect();
        for peer in held {
            self.bar(peer);
        }
        let text = crate::trust::kept_form(text);
        if keep == Keep::Yes && !self.here.trust.revocations.contains(&text) {
            self.here.trust.revocations.push(text);
            self.keep_trust();
        }
        // Every peer the list bars let go, the file's as the
        // certificates' (one record, the gate's, for every way in).
        let gone = self.rebuild();
        for (name, peer) in &gone {
            self.forget(*peer);
            self.presented.remove(peer);
            self.audited(json!({
                "at_ms": now_ms(),
                "peer": name,
                "id": peer.to_string(),
                "method": "revoke",
                "pane": null,
                "status": "revoked by the CA",
            }));
        }
        json!({
            "taken": true,
            "issued": self.crl.issued,
            "closed": gone.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>(),
        })
    }

    /// Revokes `peer` here: never allowed again (kept in the trust
    /// record, barred), disconnected now.
    fn revoke(&mut self, peer: PeerId, why: &str) {
        if self.here.trust.revoked.insert(peer) {
            self.keep_trust();
        }
        let name = self.config.name_of(&peer).unwrap_or("?").to_owned();
        self.bar(peer);
        self.forget(peer);
        // The sessions its key signed, admitted already: let go with it.
        let signed: Vec<PeerId> = self
            .chains
            .iter()
            .filter(|(held, chain)| **held != peer && chain.keys.contains(&peer))
            .map(|(held, _)| *held)
            .collect();
        for session in signed {
            self.bar(session);
            self.forget(session);
        }
        let _ = self.rebuild();
        self.audited(json!({
            "at_ms": now_ms(),
            "peer": name,
            "id": peer.to_string(),
            "method": "revoke",
            "pane": null,
            "status": why,
        }));
    }

    /// Whether `key` is a CA's this node knows: its own chain's, a held
    /// chain's, the revocation list's signer. A peer's `revoke` never
    /// bars one: that would bar every chain under it, for good; a CA is
    /// revoked by the root's own list.
    fn is_ca_key(&self, key: &PeerId) -> bool {
        let own = self
            .config
            .ca
            .as_ref()
            .and_then(|ca| ca.chain.last())
            .filter(|_| self.config.ca.as_ref().is_some_and(|ca| ca.chain.len() > 1))
            .and_then(|cert| cert.body().ok())
            .and_then(|body| crate::identity::PublicKey::try_decode_protobuf(&body.key).ok())
            .map(|key| key.to_peer_id());
        let root = self.config.ca.as_ref().map(|ca| ca.root.to_peer_id());
        own.as_ref() == Some(key)
            || root.as_ref() == Some(key)
            || self
                .crl
                .signer
                .as_ref()
                .is_some_and(|(_, signer)| signer == key)
            || self
                .chains
                .values()
                .any(|chain| chain.keys.len() > 1 && chain.keys.last() == Some(key))
    }

    /// Whether `peer` is barred here: revoked here or by the CA's list.
    fn barred(&self, peer: &PeerId) -> bool {
        self.gate.bars(peer)
    }

    /// Bars `peer` for good (revoked here, or by the CA's list): the one
    /// way a peer is barred, into the one record every way in reads (the
    /// gate: its protocols, the peers [`effective`] makes, bootstrap nodes
    /// and relays among them, [`Node::connected`]). Out of the routing
    /// table (never handed to lookups, nor asked), off the allow list,
    /// disconnected. Nothing takes a bar away: not a chain forgotten, a
    /// reload, nor a certificate presented anew.
    fn bar(&mut self, peer: PeerId) {
        self.gate.bar(peer);
        self.net.disallow(peer);
        self.net.forget_route(peer);
        self.net.disconnect(peer);
    }

    /// `peer` connected (`up`), or its last connection closed.
    /// A peer's state told (`mesh.peer`, kept by the store): connected
    /// at `addr`, or not; admitted until when. Only a peer it knows.
    fn told_peer(&mut self, peer: PeerId, addr: Option<&libp2p::Multiaddr>) {
        // One told connected and let go since (revoked, gone from the
        // file) before its connection closed: told gone under the name
        // it was told by, never left connected in the store.
        let name = match (self.config.name_of(&peer), addr) {
            (Some(name), _) => name.to_owned(),
            (None, None) => match self.told_connected.remove(&peer) {
                Some(name) => name,
                None => return,
            },
            (None, Some(_)) => return,
        };
        if addr.is_some() {
            self.told_connected.insert(peer, name.clone());
        } else {
            self.told_connected.remove(&peer);
        }
        let until = self.config.peers.get(&name).and_then(|known| known.until);
        self.tell(Local::Peer(json!({
            "name": name,
            "id": peer.to_string(),
            "connected": addr.is_some(),
            "addr": addr.map(ToString::to_string),
            "until": until,
            "at_ms": now_ms(),
        })));
    }

    fn connected(&mut self, peer: PeerId, up: bool) {
        if up {
            // A revoked peer, or one not allowed, with no allow list to
            // stop it: closed, or given its time to prove itself.
            if self.barred(&peer) {
                self.net.disconnect(peer);
            } else if !self.gate.lets_in(&peer) {
                self.unproven.entry(peer).or_insert_with(Instant::now);
            }
            // A handed-over key in use: the old one let in no more.
            if self.handed.iter().any(|handover| handover.new == peer)
                && self.handed_seen.keys.insert(peer)
            {
                let _ = self.rebuild();
            }
            // This node's handover given to a peer that has yet to take it.
            if let Some(name) = self.handing.as_ref().and(self.config.name_of(&peer)) {
                let name = name.to_owned();
                self.hand_to(&name);
            }
        } else {
            // What belongs to the peer's connections goes with the last
            // of them, all of it here: its time to prove itself (the
            // next connection's own, from when it comes), and a
            // presentation made to it (made again to the next; what is
            // under way finishes or fails itself).
            self.unproven.remove(&peer);
            if matches!(self.presented.get(&peer), Some(None)) {
                self.presented.remove(&peer);
            }
        }
    }

    /// The peers as they are made again from the file and the
    /// admissions: the one way they change, the guard told.
    /// Every peer no longer in them (barred, or its certificate expired)
    /// let go and disconnected: what it was named, and its key.
    fn rebuild(&mut self) -> Vec<(String, PeerId)> {
        self.rebuild_admitting(None)
    }

    /// [`Node::rebuild`], during `admitting`'s own admission: its grant
    /// changed by its certificate is not closed (what it opened was let in
    /// by a grant it held a moment ago; every call is checked against the
    /// new one).
    fn rebuild_admitting(&mut self, admitting: Option<PeerId>) -> Vec<(String, PeerId)> {
        let config = self.effective(&self.file);
        let before: HashSet<PeerId> = admitted(&self.config).collect();
        let gone: Vec<(String, PeerId)> = self
            .config
            .peers
            .iter()
            .filter(|(_, peer)| !config.peers.values().any(|now| now.id == peer.id))
            .map(|(name, peer)| (name.clone(), peer.id))
            .collect();
        // A peer whose grant changed is disconnected too: what it opened
        // (a stream into a pane, a channel) was let in by the old grant,
        // checked once, at its opening; it opens again under the new.
        let changed: Vec<PeerId> = self
            .config
            .peers
            .values()
            .filter(|was| {
                config
                    .peers
                    .values()
                    .any(|now| now.id == was.id && !now.same_grant(was))
            })
            .map(|was| was.id)
            .filter(|was| Some(*was) != admitting)
            .collect();
        self.config = config;
        self.guard.reload(&self.config);
        // The swarm's allow list in step with the peers, as the gate is:
        // a peer they gain (a key handed over to) let through both.
        let ids: Vec<PeerId> = self.config.peers.values().map(|peer| peer.id).collect();
        for id in ids {
            self.net.allow(id);
        }
        // Who is let in, from the peers as they are now: a peer added
        // (by a reload, a certificate) while connected is let in on its
        // connection as it is, no longer given a time to prove itself.
        self.gate.set(admitted(&self.config));
        let gate = &self.gate;
        self.unproven.retain(|peer, _| !gate.lets_in(peer));
        for (_, peer) in &gone {
            self.net.disallow(*peer);
            self.net.disconnect(*peer);
        }
        // Every peer no longer let in (a peer, bootstrap node or relay,
        // barred or gone): never handed to others' lookups again, nor
        // asked by this node's own.
        let now: HashSet<PeerId> = admitted(&self.config).collect();
        for peer in before.difference(&now) {
            self.net.forget_route(*peer);
        }
        for peer in changed {
            self.net.disconnect(peer);
        }
        gone
    }

    /// The peers `file` and the admissions make now: [`effective`], with
    /// what bars a peer here and the time.
    fn effective(&self, file: &Config) -> Config {
        let gate = &self.gate;
        let bars = |id: &PeerId| gate.bars(id);
        let now_s = now_ms() / 1000;
        let file = handed_over(
            file.clone(),
            &self.handed,
            &self.handed_seen.keys,
            &bars,
            now_s,
        );
        effective(&file, &self.admitted, &bars, now_s)
    }

    /// A certificate's time up: the peers made again, those it admitted
    /// let go (a call was refused at its end, but its gossip and its
    /// streams went on).
    fn expire(&mut self) {
        let now_s = now_ms() / 1000;
        let ended = self
            .admitted
            .values()
            .any(|(_, granted)| granted.until.is_some_and(|until| now_s > until));
        // A handover's grace over: its old key let in beside no more.
        let lasting = self
            .handed
            .iter()
            .filter(|handover| handover.lasting(now_s))
            .count();
        let graces_ended = lasting < self.handed_seen.lasting;
        self.handed_seen.lasting = lasting;
        if !ended && !graces_ended {
            return;
        }
        let ended: Vec<PeerId> = self
            .admitted
            .iter()
            .filter(|(_, (_, granted))| granted.until.is_some_and(|until| now_s > until))
            .map(|(peer, _)| *peer)
            .collect();
        for peer in ended {
            self.forget(peer);
        }
        for (name, peer) in self.rebuild() {
            self.forget(peer);
            self.presented.remove(&peer);
            let status = if self.handed.iter().any(|handover| handover.old == peer) {
                "its key handed over, its grace ended"
            } else {
                "its certificate expired"
            };
            self.audited(json!({
                "at_ms": now_ms(),
                "peer": name,
                "id": peer.to_string(),
                "method": "expire",
                "pane": null,
                "status": status,
            }));
        }
    }

    /// Takes `config` from now: peers no longer allowed disconnected, new
    /// ones allowed, topics subscribed to and left.
    fn reload(&mut self, file: Config) -> Value {
        // The file replaced; the certificates' admissions kept (they are
        // not the file's to drop), each narrowed by the file anew.
        let config = self.effective(&file);
        let kept: HashSet<PeerId> = admitted(&config).collect();
        let mut gone = Vec::new();
        for peer in self.config.peers.values() {
            if !kept.contains(&peer.id) {
                gone.push(peer.id.to_string());
                self.net.disallow(peer.id);
                self.net.disconnect(peer.id);
            }
        }
        for peer in config.peers.values() {
            self.net.allow(peer.id);
            for addr in &peer.addrs {
                self.net.add_address(peer.id, addr);
            }
        }
        if let Some(swarm) = self.net.swarm() {
            let events = &mut swarm.behaviour_mut().events;
            for topic in &self.config.subscribe {
                if !config.subscribe.contains(topic) {
                    events.unsubscribe(&gossip_topic(topic));
                }
            }
            for topic in &config.subscribe {
                let _ = events.subscribe(&gossip_topic(topic));
            }
        }
        // What the swarm is made with, at the start only: each named, so
        // a change to one is said to wait for a restart, never dropped
        // unsaid (a `[ca]` added: the allow list and the revocations
        // topic are the swarm's from its start).
        let (was, now) = (&self.config, &config);
        let restart: Vec<&str> = [
            ("listen", was.listen != now.listen),
            ("relays", was.relays != now.relays),
            ("mdns", was.mdns != now.mdns),
            ("relay", was.relay != now.relay),
            ("pnet", was.pnet != now.pnet),
            ("bootstrap", was.bootstrap != now.bootstrap),
            (
                "ca (added or taken away)",
                was.ca.is_some() != now.ca.is_some(),
            ),
        ]
        .into_iter()
        .filter_map(|(name, changed)| changed.then_some(name))
        .collect();
        let chain_of = |config: &Config| config.ca.as_ref().map(|ca| ca.chain.clone());
        // A new chain (a session renewed): presented afresh, once taken.
        let afresh = chain_of(&self.config) != chain_of(&config);
        let list_of = |config: &Config| config.ca.as_ref().and_then(|ca| ca.revocations.clone());
        let list = list_of(&config).filter(|list| Some(list) != list_of(&self.config).as_ref());
        self.file = file;
        self.rebuild();
        // A list `[ca] revocations` names now: taken as one given (only
        // when newer than the one held); then every admission checked
        // against the `[ca]` reloaded (its root, most, tags), and the
        // peers made again from what is left.
        if let Some(list) = list {
            self.take_revocations_told(&list, "the CA's", Keep::No);
        }
        // `[ca]` taken away waits for a restart, as the answer says: the
        // admissions stand until then.
        if self.config.ca.is_some() {
            self.recheck();
            self.rebuild();
        }
        if afresh {
            self.present_afresh();
        }
        json!({
            "peers": self.config.peers.len(),
            "gone": gone,
            "restart": (!restart.is_empty())
                .then(|| format!("{} take effect at a restart", restart.join(", "))),
        })
    }

    /// The peers, which are connected, and where this node listens
    /// ([`Ask::Peers`]).
    fn peers_said(&self) -> Value {
        let peers: Vec<Value> = self
            .config
            .peers
            .iter()
            .map(|(name, peer)| {
                json!({
                    "peer": name,
                    "id": peer.id.to_string(),
                    "role": peer.role.map_or("none", Role::name),
                    "tags": peer.tags,
                    "addrs": peer.addrs.iter().map(ToString::to_string).collect::<Vec<_>>(),
                    "connected": self.net.is_connected(&peer.id),
                    "at": self.remotes.get(&peer.id).map(|links| {
                        links.values().map(ToString::to_string).collect::<Vec<_>>()
                    }),
                })
            })
            .collect();
        json!({
            "id": self.id().to_string(),
            "listening": self.net.listening(),
            "over": self.net.name(),
            "peers": peers,
        })
    }

    /// An invitation for a node to be peer `name` with `role`, waiting
    /// `minutes`: its throwaway key let through the allow list.
    fn invite(&mut self, name: String, role: String, minutes: u64) -> Value {
        self.forget_old_invites();
        // Its name a new one: never another peer's, taken over on accept.
        if self.config.peers.contains_key(&name) {
            return json!({ "error": format!("{name} is a peer's name here already: invite under a new one") });
        }
        let seed: [u8; 32] = rand::random();
        match crate::invite::throwaway(seed) {
            Ok(key) => {
                let throwaway = key.public().to_peer_id();
                let minutes = minutes.clamp(1, crate::invite::MOST_MINUTES);
                let until_ms = now_ms() + minutes * 60_000;
                self.net.allow(throwaway);
                self.invites.insert(
                    throwaway,
                    Invite {
                        name,
                        role,
                        until_ms,
                        used: false,
                        grant: None,
                    },
                );
                json!({
                    "from": self.id().to_string(),
                    "addrs": self.net.listening(),
                    "seed": seed.to_vec(),
                    "minutes": minutes,
                })
            }
            Err(err) => json!({ "error": err }),
        }
    }

    /// Invitations past their time forgotten, their throwaway keys no
    /// longer let through.
    /// The invitation or code throwaway key `peer` holds, used up: it
    /// works once. Its key let through a moment more, as disallowing it
    /// closes its connection before the answer goes out.
    fn use_up(&mut self, peer: PeerId) {
        if let Some(invite) = self.invites.get_mut(&peer) {
            invite.used = true;
            invite.until_ms = now_ms() + 5_000;
        }
    }

    /// Whether node `id` may be added as peer `name`: refused when the
    /// name is another node's (adding would put it in that one's place,
    /// its tags and channels with it) or the node is a peer already under
    /// another name. Checked before the invitation is used up and the
    /// joining side told it is in.
    fn free_to_add(&self, name: &str, id: &PeerId) -> Result<(), String> {
        if let Some(known) = self.config.peers.get(name)
            && known.id != *id
        {
            return Err(format!(
                "mesh.invited: {name} is another peer's name here: invite again under a new one"
            ));
        }
        if let Some((other, _)) = self
            .config
            .peers
            .iter()
            .find(|(other, known)| known.id == *id && other.as_str() != name)
        {
            return Err(format!(
                "mesh.invited: this node is a peer here already, as {other}"
            ));
        }
        Ok(())
    }

    fn forget_old_invites(&mut self) {
        let now = now_ms();
        let old: Vec<PeerId> = self
            .invites
            .iter()
            .filter(|(_, invite)| invite.until_ms <= now)
            .map(|(key, _)| *key)
            .collect();
        for key in old {
            self.invites.remove(&key);
            // Its code is over, whatever else the key is of.
            self.net.unexpect(key);
            if !self.config.peers.values().any(|known| known.id == key) {
                self.net.disallow(key);
            }
        }
    }

    /// Enrollment codes for `grants`, working `hours`: each a throwaway
    /// key let through for one `mesh.enroll`.
    fn enroll(&mut self, grants: Vec<crate::enroll::Grant>, hours: u64) -> Value {
        let Some(ca) = self.config.ca.as_ref().filter(|ca| ca.issue.is_some()) else {
            return json!({ "error": "this node issues no certificates: [ca] issue names the issuing CA's folder" });
        };
        let root = crate::cert::key_to_text(&ca.root);
        self.forget_old_invites();
        let hours = hours.clamp(1, crate::enroll::MOST_HOURS);
        let until_ms = now_ms() + hours * 3_600_000;
        let mut codes = Vec::new();
        for grant in grants {
            let seed: [u8; 32] = rand::random();
            let key = match crate::invite::throwaway(seed) {
                Ok(key) => key,
                Err(err) => return json!({ "error": err }),
            };
            let throwaway = key.public().to_peer_id();
            self.net.expect(throwaway);
            codes.push(json!({ "name": grant.name, "seed": seed.to_vec() }));
            self.invites.insert(
                throwaway,
                Invite {
                    name: grant.name.clone(),
                    role: grant.role.clone(),
                    until_ms,
                    used: false,
                    grant: Some(grant),
                },
            );
        }
        json!({
            "from": self.id().to_string(),
            "addrs": self.net.listening(),
            "bootstrap": named(&self.config.bootstrap),
            "relays": named(&self.config.relays),
            "root": root,
            "codes": codes,
            "hours": hours,
        })
    }

    /// Whether one that joins by a code is given the private network's key
    /// with its certificate. Not over libp2p, where it could not have
    /// connected without it.
    const fn gives_network_key(&self) -> bool {
        match self.net {
            Transport::Libp2p { .. } => false,
            #[cfg(feature = "wireguard")]
            Transport::Wireguard { .. } => true,
        }
    }

    /// A server enrolled, as an enrollment code's throwaway key `peer`:
    /// its signature checked, the code used up, and a node certificate
    /// for its own key signed by the issuing CA, as the code was made
    /// for: the chain the answer. Any other peer's is refused.
    fn enrolled(&mut self, peer: PeerId, request: &Request) -> Response {
        self.forget_old_invites();
        let refused = |why: String| Response {
            ok: false,
            result: why,
        };
        let Some(dir) = self.config.ca.as_ref().and_then(|ca| ca.issue.clone()) else {
            return refused("mesh.enroll: this node issues no certificates".to_owned());
        };
        let Some(grant) = self
            .invites
            .get(&peer)
            .filter(|invite| !invite.used)
            .and_then(|invite| invite.grant.clone())
        else {
            return refused("mesh.enroll: no enrollment code waits for this key".to_owned());
        };
        let me = self.id();
        let issued = crate::guard::fresh(request.at_ms, now_ms())
            .map_err(str::to_owned)
            .and_then(|()| {
                serde_json::from_str::<Value>(&request.params).map_err(|err| err.to_string())
            })
            .and_then(|params| {
                crate::invite::check_under(crate::invite::ENROLLED, &params, &me, &peer)
            })
            .and_then(|(id, key)| {
                crate::enroll::issue(&dir, &grant, &key, now_ms() / 1000).map(|chain| (id, chain))
            });
        match issued {
            Ok((id, chain)) => {
                // Used up once the chain is issued, not before: a request
                // refused (a clock off, the CA's files) leaves the code to
                // try again. The node's one loop answers one at a time, so
                // no second gets through meanwhile.
                self.use_up(peer);
                // A certificate issued: in the audit log as every call,
                // never dropped.
                self.audited(json!({
                    "at_ms": now_ms(),
                    "peer": grant.name,
                    "id": id.to_string(),
                    "method": "mesh.enroll",
                    "pane": null,
                    "status": "ok",
                }));
                Response {
                    ok: true,
                    result: json!({
                        "chain": chain,
                        "issuer": me.to_string(),
                        "pnet_key": self.gives_network_key().then(|| {
                            self.config.pnet.as_ref().map(crate::netkey::NetworkKey::to_text)
                        }).flatten(),
                    })
                    .to_string(),
                }
            }
            Err(why) => refused(why),
        }
    }

    /// A node asked for its chain to be signed again: when this node
    /// issues and the chain is `peer`'s, holds, and was issued here, the
    /// same certificate with new dates is the answer.
    fn renewed(&mut self, peer: PeerId, request: &Request) -> Response {
        let renewed = self
            .config
            .ca
            .as_ref()
            .and_then(|ca| ca.issue.clone().map(|dir| (dir, ca.root)))
            .ok_or_else(|| "mesh.renew: this node issues no certificates".to_owned())
            .and_then(|issuing| {
                crate::guard::fresh(request.at_ms, now_ms())
                    .map_err(str::to_owned)
                    .map(|()| issuing)
            })
            .and_then(|issuing| {
                serde_json::from_str::<String>(&request.params)
                    .map_err(|err| err.to_string())
                    .map(|text| (issuing, text))
            })
            .and_then(|((dir, root), text)| {
                let (gate, crl) = (&self.gate, &self.crl);
                crate::enroll::renew(
                    &dir,
                    &root,
                    &peer,
                    &text,
                    now_ms() / 1000,
                    &|serial, key| gate.bars(key) || crl.revokes(serial, key),
                )
            });
        // Each certificate signed here leaves its line, as one enrolled
        // does: a line a while for each peer, asked in a loop or not.
        if let Some(unwritten) = self.audit.refusal(peer, "renew") {
            let status = match &renewed {
                Ok(_) => "ok: renewed".to_owned(),
                Err(why) => format!("refused: {why}"),
            };
            let status = match unwritten {
                0 => status,
                more => format!("{status} ({more} lines before not written)"),
            };
            self.audited(json!({
                "at_ms": now_ms(),
                "peer": self.config.name_of(&peer).unwrap_or("?"),
                "id": peer.to_string(),
                "method": "mesh.renew",
                "pane": null,
                "status": status,
            }));
        }
        match renewed {
            Ok(chain) => Response {
                ok: true,
                result: json!(chain).to_string(),
            },
            Err(why) => Response {
                ok: false,
                result: why,
            },
        }
    }

    /// This node's chain, when `[ca] issuer` names who issued it and a
    /// third or less of its time is left: renewal asked of the issuer
    /// (once an hour at most), and its answer, when one came, kept
    /// where the chain was and presented to the peers from now on.
    fn renew_own(&mut self) {
        if let Some(waiting) = self.renewing.0.as_mut() {
            match waiting.try_recv() {
                Err(oneshot::error::TryRecvError::Empty) => return,
                Err(oneshot::error::TryRecvError::Closed) => self.renewing.0 = None,
                Ok(answer) => {
                    self.renewing.0 = None;
                    match answer.and_then(|chain| self.take_renewed(&chain)) {
                        Ok(()) => eprintln!("imux mesh: this node's certificate renewed"),
                        Err(err) => eprintln!("imux mesh: renewing the certificate: {err}"),
                    }
                }
            }
        }
        let Some(ca) = self.config.ca.as_ref() else {
            return;
        };
        let (Some(issuer), Some(_)) = (ca.issuer, ca.chain_at.as_ref()) else {
            return;
        };
        let asked_lately = self
            .renewing
            .1
            .is_some_and(|asked| asked.elapsed() < RENEW_EVERY);
        if asked_lately || !crate::enroll::due(&ca.chain, now_ms() / 1000) {
            return;
        }
        let text: String = self
            .own_chain()
            .iter()
            .map(|cert| cert.to_text() + "\n")
            .collect();
        let (reply, answer) = oneshot::channel();
        self.renewing = (Some(answer), Some(Instant::now()));
        self.reach(
            issuer,
            Box::new(move |node: &mut Self| {
                let id = node
                    .net
                    .call(issuer, request("mesh.renew", &Value::String(text), None));
                node.waiting.insert(id, reply);
            }),
        );
    }

    /// The chain this node presents: its session certificate first when
    /// its own key is on a token, then `[ca] chain`'s.
    fn own_chain(&self) -> Vec<crate::cert::Cert> {
        let chain = self
            .config
            .ca
            .iter()
            .flat_map(|ca| ca.chain.iter().cloned());
        match &self.own {
            Some(own)
                if self
                    .config
                    .ca
                    .as_ref()
                    .is_some_and(|ca| !ca.chain.is_empty()) =>
            {
                std::iter::once(own.session.clone()).chain(chain).collect()
            }
            _ => chain.collect(),
        }
    }

    /// Its own key on a token: the session certificate renewed with a
    /// third of its day left, signed on a thread of its own (it waits for
    /// a touch, the person asked for one), tried again
    /// [`crate::tokenkey::RETRY`] on when it failed. Presented afresh to
    /// every peer once renewed.
    fn renew_session(&mut self) {
        let me = self.id();
        let Some(own) = self.own.as_mut() else {
            return;
        };
        // A renewal under way: its answer, when it came.
        let came = match own.signing.as_mut().map(oneshot::Receiver::try_recv) {
            None => None,
            Some(Err(oneshot::error::TryRecvError::Empty)) => return,
            Some(Err(oneshot::error::TryRecvError::Closed)) => {
                Some(Err("the signing ended".to_owned()))
            }
            Some(Ok(answer)) => Some(answer),
        };
        let said = match came {
            Some(Ok(session)) => {
                own.signing = None;
                own.session = session;
                self.present_afresh();
                self.tell(Local::Notice(
                    "mesh: this node's session certificate renewed, for a day".to_owned(),
                ));
                return;
            }
            Some(Err(why)) => {
                own.signing = None;
                Some(format!(
                    "mesh: this node's session certificate not renewed: {why}"
                ))
            }
            None => None,
        };
        let now = now_ms() / 1000;
        let tried_lately = own
            .tried
            .is_some_and(|tried| tried.elapsed() < crate::tokenkey::RETRY);
        let begun = if tried_lately || !crate::tokenkey::due(&own.session, now) {
            None
        } else {
            crate::cert::key_of(&me).map(|public| {
                own.tried = Some(Instant::now());
                let (reply, signing) = oneshot::channel();
                own.signing = Some(signing);
                let token = own.token.clone();
                let slot = token.at.slot.clone();
                tokio::task::spawn_blocking(move || {
                    let _ = reply.send(token.sign(&public, now));
                });
                format!(
                    "mesh: touch the YubiKey (slot {slot}) to renew this node's session certificate"
                )
            })
        };
        for text in said.into_iter().chain(begun) {
            self.tell(Local::Notice(text));
        }
    }

    /// A renewed chain `answer` (its text, as JSON): checked to hold for
    /// this node, kept where the last was, and presented from now on.
    fn take_renewed(&mut self, answer: &Value) -> Result<(), String> {
        let text = answer.as_str().ok_or("the answer is no chain")?;
        let me = self.id();
        let session = self.own.as_ref().map(|own| own.session.clone());
        let ca = self.config.ca.as_mut().ok_or("no [ca]")?;
        let at = ca.chain_at.clone().ok_or("no chain named")?;
        let chain = crate::cert::chain_from_text(text)?;
        // Checked as it is presented: behind the session, on a token.
        let presented: Vec<_> = session.into_iter().chain(chain.iter().cloned()).collect();
        crate::cert::check(&presented, &ca.root, &me, now_ms() / 1000, &|_, _| false)?;
        at.write(text)?;
        ca.chain.clone_from(&chain);
        // The configuration's too: the configuration is made again from it at each
        // rebuild, which would present the old chain once more.
        if let Some(ca) = self.file.ca.as_mut() {
            ca.chain = chain;
        }
        // Each peer is shown the new chain: those connected at once.
        self.present_afresh();
        Ok(())
    }

    /// A node accepted an invitation, as its throwaway key `peer`: checked
    /// (its key, its signature), the invitation used up, and the node
    /// told to the session to add as the peer it names. Any other peer's
    /// `mesh.invited` is refused: it is an invitation's alone.
    fn invited(&mut self, peer: PeerId, request: &Request) -> Response {
        self.forget_old_invites();
        let refused = |why: String| Response {
            ok: false,
            result: why,
        };
        let Some((name, role)) = self
            .invites
            .get(&peer)
            .filter(|invite| !invite.used && invite.grant.is_none())
            .map(|invite| (invite.name.clone(), invite.role.clone()))
        else {
            return refused("mesh.invited: no invitation waits for this key".to_owned());
        };
        let me = self.id();
        let params = crate::guard::fresh(request.at_ms, now_ms())
            .map_err(str::to_owned)
            .and_then(|()| {
                serde_json::from_str::<Value>(&request.params).map_err(|err| err.to_string())
            });
        let joined = params
            .and_then(|params| {
                crate::invite::check(&params, &me, &peer).map(|id| (id, params["addrs"].clone()))
            })
            .and_then(|(id, addrs)| self.free_to_add(&name, &id).map(|()| (id, addrs)));
        match joined {
            Ok((id, addrs)) => {
                self.use_up(peer);
                self.audited(json!({
                    "at_ms": now_ms(),
                    "peer": name,
                    "id": id.to_string(),
                    "method": "mesh.invited",
                    "pane": null,
                    "status": "ok",
                }));
                // The invitation is spent: the peer it adds must reach the
                // session, so kept, never dropped with a full queue.
                self.keep(Local::Invited(json!({
                    "name": name,
                    "id": id.to_string(),
                    "role": role,
                    "addr": addrs,
                })));
                Response {
                    ok: true,
                    result: json!({ "id": me.to_string(), "name": name }).to_string(),
                }
            }
            Err(why) => refused(why),
        }
    }

    /// A peer presented its chain: admitted when it checks out, this
    /// node's own chain the answer.
    fn cert_asked(&mut self, peer: PeerId, request: &Request) -> Response {
        let admitted = crate::guard::fresh(request.at_ms, now_ms())
            .map_err(str::to_owned)
            .and_then(|()| {
                serde_json::from_str::<String>(&request.params).map_err(|err| err.to_string())
            })
            .and_then(|text| self.admit(peer, &text));
        match admitted {
            Ok(_) => {
                let ours: String = self
                    .own_chain()
                    .iter()
                    .map(|cert| cert.to_text() + "\n")
                    .collect();
                Response {
                    ok: true,
                    result: Value::String(ours).to_string(),
                }
            }
            Err(why) => {
                // Strangers may come with a new key each time: a line a
                // while, as for one with no certificate, not one each.
                if let Some(unwritten) = self.audit.refusal(peer, "admit") {
                    let status = match unwritten {
                        0 => format!("refused: {why}"),
                        more => format!("refused: {why} ({more} refusals before not written)"),
                    };
                    self.audited(json!({
                        "at_ms": now_ms(),
                        "peer": "?",
                        "id": peer.to_string(),
                        "method": "admit",
                        "pane": null,
                        "status": status,
                    }));
                }
                // A peer let in by its ID (mesh.toml, the store) stays: its
                // chain is refused, never its calls, as a node of no `[ca]`
                // takes no certificates yet answers the peers it lists.
                if self.config.name_of(&peer).is_none() {
                    self.net.disconnect(peer);
                }
                Response {
                    ok: false,
                    result: why,
                }
            }
        }
    }

    /// A peer asked for a pane's stream: checked as reading the pane
    /// (`output`, `events`) or typing into it (`input`, an operator's,
    /// at its typing rate), then piped to the session's.
    fn stream_asked(&mut self, peer: PeerId, request: &Request, stream: Stream) {
        let params: Value = serde_json::from_str(&request.params).unwrap_or(Value::Null);
        // The pane read once: what is checked is what is piped. The
        // audit keeps what was asked, as a request's audit does.
        let parsed = imux_kernel::params::pane(params.get("pane"));
        let pane = parsed.clone().ok().flatten().map(u64::from);
        let mut entry = json!({
            "at_ms": now_ms(),
            "peer": self.guard.name(&peer).unwrap_or("?"),
            "id": peer.to_string(),
            "method": format!("stream {}", request.method),
            "pane": params.get("pane").cloned().unwrap_or(Value::Null),
        });
        let kind = request.method.clone();
        let checked = parsed
            .and_then(|_| match kind.as_str() {
                "output" | "events" => Ok("pane.read"),
                // Starting a gated pane's program is typing into it.
                "input" | "gate" => Ok("pane.type"),
                other => Err(format!(
                    "{other}: not a stream (output, events, input, gate)"
                )),
            })
            .and_then(|method| {
                let checked = Request {
                    method: method.to_owned(),
                    ..request.clone()
                };
                self.guard.check(&peer, &checked, &params, now_ms())
            })
            .and_then(|lets| {
                if matches!(kind.as_str(), "input" | "gate") && lets.role < Role::Operator {
                    Err(format!("{kind} needs the operator role"))
                } else {
                    Ok(lets)
                }
            })
            .and_then(|lets| {
                self.here
                    .imux
                    .clone()
                    .map(|imux| (lets, imux))
                    .ok_or_else(|| "streams are off on this node".to_owned())
            })
            // Held until the stream's task ends, however it ends.
            .and_then(|(lets, imux)| {
                self.streams
                    .take(peer, MOST_STREAMS)
                    .map(|open| (lets, imux, open))
            });
        match checked {
            Err(why) => {
                entry["status"] = format!("refused: {why}").into();
                self.audited_refusal(peer, entry);
                refuse(stream, why);
            }
            Ok((lets, imux, open)) => {
                entry["status"] = "ok".into();
                entry["role"] = lets.role.name().into();
                self.audited(entry);
                if lets.typed {
                    self.tell(Local::Typed {
                        peer: lets.peer,
                        pane: pane.map_or(Value::Null, Value::from),
                    });
                }
                // The peer's own allowance, which its typed calls take
                // from too: every byte it pipes in is charged to it.
                let Some(typing) = self.guard.typing(&peer) else {
                    return;
                };
                let session = self.here.session.clone();
                tokio::spawn(async move {
                    let _open = open;
                    if let Err(err) = pipe(&imux, &session, pane, &kind, typing, stream).await {
                        eprintln!("imux mesh: a peer's {kind} stream: {err}");
                    }
                });
            }
        }
    }

    /// A peer asked to run a command ([`wire::RUN`]): checked as the
    /// `pane.open` it makes (an operator's; a narrowed one's only with a
    /// command line allowed), then run here, every step this node's own
    /// call to its session ([`Ran`]).
    fn run_asked(&mut self, peer: PeerId, request: &Request, stream: Stream) {
        let params: Value = serde_json::from_str(&request.params).unwrap_or(Value::Null);
        let tty = params.get("tty").and_then(Value::as_bool).unwrap_or(false);
        let go = params.get("start").and_then(Value::as_str) == Some("go");
        // Gated: it starts once its output is read here; held: its exit
        // read before the pane goes.
        let mut open = json!({ "command": params.get("command"), "gate": true, "hold": true });
        if let Some(cwd) = params.get("cwd").filter(|cwd| !cwd.is_null()) {
            open["cwd"] = cwd.clone();
        }
        if let Some(size) = run_size(params.get("size")) {
            open["size"] = size;
        }
        let mut entry = json!({
            "at_ms": now_ms(),
            "peer": self.guard.name(&peer).unwrap_or("?"),
            "id": peer.to_string(),
            "method": "run",
            "pane": null,
        });
        let checked = self
            .guard
            .check(
                &peer,
                &Request {
                    method: "pane.open".to_owned(),
                    ..request.clone()
                },
                &open,
                now_ms(),
            )
            .and_then(|lets| {
                if lets.role < Role::Operator {
                    Err("run needs the operator role".to_owned())
                } else {
                    Ok(lets)
                }
            })
            .and_then(|lets| {
                self.here
                    .imux
                    .clone()
                    .map(|imux| (lets, imux))
                    .ok_or_else(|| "streams are off on this node".to_owned())
            })
            // Held until the run's task ends, however it ends.
            .and_then(|(lets, imux)| {
                self.runs
                    .take(peer, MOST_RUNS)
                    .map(|going| (lets, imux, going))
            });
        match checked {
            Err(why) => {
                entry["status"] = format!("refused: {why}").into();
                self.audited_refusal(peer, entry);
                refuse(stream, why);
            }
            Ok((lets, imux, going)) => {
                entry["status"] = "ok".into();
                entry["role"] = lets.role.name().into();
                self.audited(entry);
                // This node's, not the peer's to give (so not checked as
                // the peer's): owned by this extension's connection to its
                // session, which closes the pane if that ends first (this
                // node killed, or ended), so no program a peer ran outlives
                // what was to read it; and, with no tty, nothing typed into
                // it, what its terminal would echo (its answers to the
                // program's queries) not echoed into its output.
                open["owned"] = true.into();
                open["no_echo"] = (!tty).into();
                let ran = Ran {
                    local: self.local.clone(),
                    told: self.ran.0.clone(),
                    peer,
                    role: lets.role,
                    imux,
                    session: self.here.session.clone(),
                    typing: self.guard.typing(&peer),
                    tty,
                    go,
                };
                tokio::spawn(async move {
                    let _going = going;
                    if let Err(err) = ran.run(open, stream).await {
                        eprintln!("imux mesh: a peer's run: {err}");
                    }
                });
            }
        }
    }

    /// A stream on the forward protocol from a peer: a connection to a
    /// service here (`forward`, checked as `forward.connect`), a port
    /// listened on here for it (`forward.listen`, `-R`), or a connection
    /// that came to that port, taken (`forward.take`). Each is checked as
    /// a call is, then against `[forward]` and its role, and audited.
    fn forward_asked(&mut self, peer: PeerId, request: &Request, stream: Stream) {
        let params: Value = serde_json::from_str(&request.params).unwrap_or(Value::Null);
        let listener = params["listener"].as_u64().unwrap_or(0);
        let method = match request.method.as_str() {
            "forward" => "forward.connect",
            "forward.listen" => "forward.listen",
            "forward.take" => "forward.take",
            other => {
                refuse(stream, format!("{other}: not a forward"));
                return;
            }
        };
        let mut entry = json!({
            "at_ms": now_ms(),
            "peer": self.guard.name(&peer).unwrap_or("?"),
            "id": peer.to_string(),
            "method": method,
        });
        // What it reaches or listens on; none for a take.
        let service =
            (method != "forward.take").then(|| crate::forward::Service::from_params(&params));
        match &service {
            None => entry["listener"] = listener.into(),
            Some(Ok(service)) => entry["service"] = service.said().into(),
            Some(Err(_)) => {}
        }
        let checked = match service {
            Some(Err(why)) => Err(why),
            Some(Ok(service)) => self
                .forward_checked(peer, request, method, &params, Some(&service))
                .map(|(lets, going, taken)| (lets, going, taken, Some(service))),
            None => self
                .forward_checked(peer, request, method, &params, None)
                .map(|(lets, going, taken)| (lets, going, taken, None)),
        };
        let (lets, going, taken, service) = match checked {
            Err(why) => {
                entry["status"] = format!("refused: {why}").into();
                self.audited_refusal(peer, entry);
                refuse(stream, why);
                return;
            }
            Ok(checked) => checked,
        };
        entry["status"] = "ok".into();
        entry["role"] = lets.role.name().into();
        self.audited(entry);
        let said = service.as_ref().map(crate::forward::Service::said);
        let (op, path) = match (&taken, method) {
            (Some((_, at)), _) => ("forward", format!("{at} (-R)")),
            (None, "forward.listen") => ("listen", said.unwrap_or_default()),
            (None, _) => ("forward", said.unwrap_or_default()),
        };
        let row = self.going.start(json!({
            "peer": self.guard.name(&peer).unwrap_or("?"),
            "id": peer.to_string(),
            "op": op,
            "path": path,
            "at_ms": now_ms(),
        }));
        let ports = self.forwarding.ports.clone();
        let peer = peer.to_string();
        tokio::spawn(async move {
            let _going = going;
            match (taken, service) {
                (Some((conn, _)), _) => forwarded(stream, Ok(conn), &row).await,
                (None, Some(service)) if method == "forward.listen" => {
                    ports.serve(&peer, &service, stream).await;
                }
                (None, Some(service)) => {
                    let conn = service.connect().await;
                    forwarded(stream, conn, &row).await;
                }
                (None, None) => {}
            }
        });
    }

    /// A forward's stream checked: as a call is (`method`), then against
    /// `[forward]` and its role, then counted against the peer's most;
    /// for `forward.take`, the connection taken from the peer's port.
    fn forward_checked(
        &mut self,
        peer: PeerId,
        request: &Request,
        method: &str,
        params: &Value,
        service: Option<&crate::forward::Service>,
    ) -> Result<(Let, Counted, Option<crate::forward::Taken>), String> {
        let said = service
            .map(crate::forward::Service::said)
            .unwrap_or_default();
        let listener = params["listener"].as_u64().unwrap_or(0);
        let forwards = &self.config.forward;
        self.guard
            .check(
                &peer,
                &Request {
                    method: method.to_owned(),
                    ..request.clone()
                },
                params,
                now_ms(),
            )
            .and_then(|lets| {
                if lets.role < forwards.role {
                    return Err(format!(
                        "{method} needs the {} role here",
                        forwards.role.name()
                    ));
                }
                match method {
                    "forward.connect" if forwards.allow.is_empty() => {
                        Err("this node forwards nowhere ([forward] allow in mesh.toml)".to_owned())
                    }
                    "forward.connect"
                        if !service.is_some_and(|service| forwards.allows(service)) =>
                    {
                        Err(format!("{said}: not where this node forwards"))
                    }
                    "forward.listen" if forwards.listen.is_empty() => Err(
                        "this node listens for no one ([forward] listen in mesh.toml)".to_owned(),
                    ),
                    "forward.listen"
                        if !service.is_some_and(|service| forwards.listens(service)) =>
                    {
                        Err(format!("{said}: not where this node listens"))
                    }
                    _ => Ok(lets),
                }
            })
            .and_then(|lets| {
                let most = if method == "forward.listen" {
                    crate::forward::LISTENERS
                } else {
                    crate::forward::MOST
                };
                let counts = if method == "forward.listen" {
                    &self.forwarding.listens
                } else {
                    &self.forwarding.connections
                };
                counts.take(peer, most).map(|going| (lets, going))
            })
            .and_then(|(lets, going)| {
                // A connection that came to this peer's port, its oldest
                // waiting: none, or another's, refused.
                let taken = if method == "forward.take" {
                    Some(self.forwarding.ports.take(&peer.to_string(), listener)?)
                } else {
                    None
                };
                Ok((lets, going, taken))
            })
    }

    /// The store's index of chunks, through the session's imux.
    fn chunk_index(&self) -> crate::files::Indexed {
        let imux = self.here.imux.clone()?;
        let session = Some(self.here.session.clone());
        Some(std::sync::Arc::new(crate::files::StoreIndex::new(
            imux, session,
        )))
    }

    fn file_asked(&mut self, peer: PeerId, request: &Request, stream: Stream) {
        let params: Value = serde_json::from_str(&request.params).unwrap_or(Value::Null);
        let op = params
            .get("op")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let asked = params
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let force = params
            .get("force")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let method = format!("file.{op}");
        let mut entry = json!({
            "at_ms": now_ms(),
            "peer": self.guard.name(&peer).unwrap_or("?"),
            "id": peer.to_string(),
            "method": method,
            "path": asked,
        });
        let shares = self.config.files.clone();
        let checked = if request.method != "file" {
            Err(format!("{}: not a transfer", request.method))
        } else if !["get", "put", "chunks"].contains(&op.as_str()) {
            Err(format!("{op:?}: get, put or chunks"))
        } else {
            self.guard
                .check(
                    &peer,
                    &Request {
                        method: method.clone(),
                        ..request.clone()
                    },
                    &params,
                    now_ms(),
                )
                .and_then(|lets| {
                    if lets.role < shares.role {
                        Err(format!(
                            "{method} needs the {} role here",
                            shares.role.name()
                        ))
                    } else {
                        Ok(lets)
                    }
                })
                .and_then(|lets| {
                    // Chunks by hash: each checked against the shares as
                    // it is read ([`crate::files::serve_chunks`]).
                    if op == "chunks" {
                        return Ok((lets, PathBuf::new()));
                    }
                    shares.resolve(&asked, op == "put").map(|path| (lets, path))
                })
                .and_then(|(lets, path)| {
                    self.files
                        .take(peer, MOST_FILES)
                        .map(|going| (lets, path, going))
                })
        };
        match checked {
            Err(why) => {
                entry["status"] = format!("refused: {why}").into();
                self.audited_refusal(peer, entry);
                refuse(stream, why);
            }
            Ok((lets, path, going)) => {
                entry["status"] = "ok".into();
                entry["role"] = lets.role.name().into();
                entry["real"] = path.display().to_string().into();
                self.audited(entry);
                let index = self.chunk_index();
                let row = self.going.start(json!({
                    "peer": self.guard.name(&peer).unwrap_or("?"),
                    "id": peer.to_string(),
                    "op": op,
                    "path": path.display().to_string(),
                    "at_ms": now_ms(),
                }));
                let job = Transfer {
                    row,
                    op,
                    path,
                    force,
                    shares,
                    index,
                };
                tokio::spawn(async move {
                    let _going = going;
                    job.run(stream, &method).await;
                });
            }
        }
    }

    /// A peer asked for a channel of topics: checked as a call is, then
    /// bridged to the session (`imux channel`): what is published under
    /// them here goes to it; what it sends is published here where its
    /// `publish` lets it.
    fn channel_asked(&mut self, peer: PeerId, request: &Request, stream: Stream) {
        let params: Value = serde_json::from_str(&request.params).unwrap_or(Value::Null);
        // A topic that is not text is refused below with the rest: none
        // dropped from the list unseen.
        let (topics, wrong) = match imux_kernel::params::words(&params, "topics") {
            Ok(topics) => (topics, None),
            Err(err) => (Vec::new(), Some(err)),
        };
        let mut entry = json!({
            "at_ms": now_ms(),
            "peer": self.guard.name(&peer).unwrap_or("?"),
            "id": peer.to_string(),
            "method": "channel",
            "topics": topics,
        });
        let checked = if request.method != "channel" {
            Err(format!("{}: not a channel", request.method))
        } else if let Some(wrong) = wrong {
            Err(wrong)
        } else if topics.is_empty() || topics.len() > MOST_TOPICS {
            Err(format!(
                "a channel names 1 to {MOST_TOPICS} topics (`crew`, `crew.*`)"
            ))
        } else {
            topics
                .iter()
                .try_for_each(|topic| imux_kernel::pattern_allowed(topic))
                .and_then(|()| self.guard.check(&peer, request, &params, now_ms()))
                .and_then(|lets| match topics.iter().find(|topic| crate::guard::reaches_host_topic(topic)) {
                    Some(topic) if lets.role < Role::Admin => Err(format!(
                        "{topic}: the session's own topics (what was typed, notes, panes): an admin's channel alone"
                    )),
                    _ => Ok(lets),
                })
        }
        .and_then(|lets| {
            self.here
                .imux
                .clone()
                .map(|imux| (lets, imux))
                .ok_or_else(|| "channels are off on this node".to_owned())
        });
        // This link takes the channel's session side over: the link
        // before it (gone, or not yet seen to be) stopped, what waited
        // for a link sent on this one. A new side only within the
        // peer's [`MOST_CHANNELS`].
        let key = (peer, topics);
        let checked = checked
            .and_then(|(lets, imux)| self.channels.link(&key).map(|linked| (lets, imux, linked)));
        match checked {
            Err(why) => {
                entry["status"] = format!("refused: {why}").into();
                self.audited_refusal(peer, entry);
                refuse(stream, why);
            }
            Ok((lets, imux, (side, link, stop))) => {
                entry["status"] = "ok".into();
                entry["role"] = lets.role.name().into();
                self.audited(entry);
                let publish = self
                    .config
                    .peers
                    .values()
                    .find(|known| known.id == peer)
                    .map(|known| known.publish.clone())
                    .unwrap_or_default();
                let session = self.here.session.clone();
                let channels = self.channels.clone();
                let began = Instant::now();
                tokio::spawn(async move {
                    let served = async {
                        let mut stream = stream;
                        let mut side = side.lock_owned().await;
                        if side.as_ref().is_none_or(Held::ended) {
                            *side = Some(Held::start(&imux, &session, &key.1)?);
                        }
                        let held = side.as_mut().ok_or("no session side")?;
                        wire::send(
                            &mut stream,
                            &Response {
                                ok: true,
                                result: "{}".to_owned(),
                            },
                        )
                        .await
                        .map_err(|err| err.to_string())?;
                        tokio::select! {
                            bridged = bridge(held, stream, &publish, false) => bridged,
                            _ = stop => Ok(()),
                        }
                    };
                    if let Err(err) = served.await {
                        eprintln!("imux mesh: a peer's channel: {err}");
                    }
                    channels.ended(key, link, began.elapsed());
                });
            }
        }
    }

    /// A peer's request: checked, then made of the session.
    fn request(&mut self, peer: PeerId, request: &Request, channel: AnswerTo) {
        // Asked of a node before it knows the peer: each checks who asks
        // itself (a chain, a code's throwaway key), never by the guard.
        if matches!(
            request.method.as_str(),
            "mesh.cert" | "mesh.invited" | "mesh.enroll" | "mesh.renew" | "mesh.handover"
        ) {
            let response = match request.method.as_str() {
                "mesh.cert" => self.cert_asked(peer, request),
                "mesh.handover" => self.handover_asked(peer, request),
                "mesh.invited" => self.invited(peer, request),
                "mesh.enroll" => self.enrolled(peer, request),
                _ => self.renewed(peer, request),
            };
            self.net.answer(channel, response);
            return;
        }
        let params: Value = if request.params.is_empty() {
            json!({})
        } else {
            serde_json::from_str(&request.params).unwrap_or(Value::Null)
        };
        let mut entry = json!({
            "at_ms": now_ms(),
            "peer": self.guard.name(&peer).unwrap_or("?"),
            "id": peer.to_string(),
            "method": request.method,
            "pane": params.get("pane").cloned().unwrap_or(Value::Null),
        });
        let lets = self.guard.check(&peer, request, &params, now_ms());
        let lets = match lets {
            Ok(lets) => lets,
            Err(why) => {
                entry["status"] = format!("refused: {why}").into();
                self.audited_refusal(peer, entry);
                self.net.answer(
                    channel,
                    Response {
                        ok: false,
                        result: why,
                    },
                );
                return;
            }
        };
        entry["role"] = lets.role.name().into();
        let (reply, answer) = oneshot::channel();
        let sent = self.local.try_send(Local::Call {
            method: request.method.clone(),
            params,
            role: lets.role,
            reply,
        });
        let asked = Asked {
            peer,
            name: lets.peer,
            method: request.method.clone(),
            typed: lets.typed,
            entry,
        };
        self.answering.push(Box::pin(async move {
            let answer = match sent {
                Ok(()) => answer
                    .await
                    .unwrap_or_else(|_| Err("the session is gone".to_owned())),
                Err(_) => Err("busy: too many requests waiting".to_owned()),
            };
            (answer, channel, asked)
        }));
    }
}

/// The most topics one channel names.
const MOST_TOPICS: usize = 16;

/// The most channels (topic lists) one peer has here at once, open or
/// in their [`HELD_GRACE`]: each is an `imux channel` of its own, so a
/// peer may not start them without end.
const MOST_CHANNELS: usize = 16;

/// The most pane streams one peer has open here at once: each is an
/// `imux stream` of its own while it is open.
const MOST_STREAMS: usize = 32;

/// The most runs one peer has going here at once: each is a pane, and
/// an `imux` reading it, while it runs.
const MOST_RUNS: usize = 16;

/// The most transfers of files a peer has going at once.
const MOST_FILES: usize = 4;

/// A channel whose first link lasted less than this was never in use:
/// its session side let go at once, not kept for [`HELD_GRACE`].
const SHORT_LINK: Duration = Duration::from_secs(1);

/// How long a channel's session side a peer opened waits for the peer's
/// next link once its link ends: then let go (its `imux channel` ended),
/// so a peer cannot leave sides piling up.
const HELD_GRACE: Duration = Duration::from_secs(60);

/// A channel a peer opened here: its peer and topics.
type ChannelKey = (PeerId, Vec<String>);

/// The session sides of the channels peers opened here, kept across
/// their links ([`Held`]), each for [`HELD_GRACE`] past its last.
#[derive(Clone, Default)]
struct Channels(Arc<std::sync::Mutex<HashMap<ChannelKey, ChannelSlot>>>);

/// A link of a channel: its session side, the link's number, and what
/// stops it.
type Linked = (
    Arc<tokio::sync::Mutex<Option<Held>>>,
    u64,
    tokio::sync::oneshot::Receiver<()>,
);

/// One channel's session side, and its link now.
#[derive(Default)]
struct ChannelSlot {
    side: Arc<tokio::sync::Mutex<Option<Held>>>,
    /// The number of its link now: links count up.
    link: u64,
    /// Stops its link now, for the next to take over.
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}

impl Channels {
    /// A new link for channel `key`: the one before it stopped; the
    /// channel's session side, this link's number, and what stops it.
    ///
    /// # Errors
    /// When `key` is a channel its peer does not have yet and it has
    /// [`MOST_CHANNELS`] already.
    fn link(&self, key: &ChannelKey) -> Result<Linked, String> {
        let mut slots = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if !slots.contains_key(key)
            && slots.keys().filter(|(peer, _)| *peer == key.0).count() >= MOST_CHANNELS
        {
            return Err(format!(
                "busy: {MOST_CHANNELS} channels open here already (closed ones are let go a minute after)"
            ));
        }
        let slot = slots.entry(key.clone()).or_default();
        if let Some(stop) = slot.stop.take() {
            let _ = stop.send(());
        }
        slot.link += 1;
        let (stop, stopped) = tokio::sync::oneshot::channel();
        slot.stop = Some(stop);
        Ok((Arc::clone(&slot.side), slot.link, stopped))
    }

    /// Link `link` of channel `key` ended after `lasted`: its session
    /// side let go after [`HELD_GRACE`], unless a link came since; at
    /// once when it was the channel's first link and lasted less than
    /// [`SHORT_LINK`] (opened and closed: nothing to keep it for).
    fn ended(&self, key: ChannelKey, link: u64, lasted: Duration) {
        if link == 1 && lasted < SHORT_LINK {
            let mut slots = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            if slots.get(&key).is_some_and(|slot| slot.link == link) {
                slots.remove(&key);
            }
            return;
        }
        let channels = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(HELD_GRACE).await;
            let mut slots = channels.0.lock().unwrap_or_else(PoisonError::into_inner);
            if slots.get(&key).is_some_and(|slot| slot.link == link) {
                slots.remove(&key);
            }
        });
    }
}

/// A node's forwards for its peers: the connections each has forwarded
/// through it, the ports each has it listen on (`-R`), and those ports
/// with the connections waiting there.
struct Forwarding {
    connections: Counts,
    listens: Counts,
    ports: crate::forward::Listeners,
}

impl Forwarding {
    fn new() -> Self {
        Self {
            connections: Counts::new("forwards"),
            listens: Counts::new("listeners"),
            ports: crate::forward::Listeners::default(),
        }
    }
}

/// How many of something each peer holds here now (its pane streams,
/// its runs), and what they are called.
#[derive(Clone)]
struct Counts(Arc<std::sync::Mutex<HashMap<PeerId, usize>>>, &'static str);

impl Counts {
    /// None held yet, of what is called `what`.
    fn new(what: &'static str) -> Self {
        Self(Arc::default(), what)
    }

    /// One more for `peer`, given back when what is returned is dropped.
    ///
    /// # Errors
    /// When `peer` holds `most` already.
    fn take(&self, peer: PeerId, most: usize) -> Result<Counted, String> {
        let mut counts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let count = counts.entry(peer).or_default();
        if *count >= most {
            return Err(format!("busy: {most} {} open here already", self.1));
        }
        *count += 1;
        Ok(Counted {
            counts: self.clone(),
            peer,
        })
    }

    /// How many `peer` holds now.
    #[cfg(test)]
    fn of(&self, peer: &PeerId) -> usize {
        let counts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        counts.get(peer).copied().unwrap_or(0)
    }
}

/// One of a peer's [`Counts`], held: given back when dropped.
struct Counted {
    counts: Counts,
    peer: PeerId,
}

impl Drop for Counted {
    fn drop(&mut self) {
        let mut counts = self.counts.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = counts.get_mut(&self.peer) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                counts.remove(&self.peer);
            }
        }
    }
}

/// The most lines a channel's session side keeps for a link that is
/// down: past it, `imux channel` waits (the session's own backlog then
/// drops what a slow reader misses).
const HELD_LINES: usize = 4096;

/// A channel's side in this session (`imux channel`), outliving its
/// links: what the session publishes while no link is up waits, up to
/// [`HELD_LINES`], and the line being sent when a link ended is sent
/// first on the next. A channel opened again loses nothing in between.
pub struct Held {
    _child: tokio::process::Child,
    to: tokio::process::ChildStdin,
    lines: tokio::sync::mpsc::Receiver<Vec<u8>>,
    unsent: Option<Vec<u8>>,
}

impl Held {
    /// `imux channel` of `topics` in session `session`, started.
    ///
    /// # Errors
    /// When it does not start.
    pub fn start(imux: &Path, session: &str, topics: &[String]) -> Result<Self, String> {
        use tokio::io::AsyncBufReadExt as _;
        let mut child = tokio::process::Command::new(imux)
            .args(["channel", "-t", session])
            .args(topics)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|err| format!("{}: {err}", imux.display()))?;
        let to = child.stdin.take().ok_or("no way into the channel")?;
        let from = child.stdout.take().ok_or("no way out of the channel")?;
        let (send, lines) = tokio::sync::mpsc::channel(HELD_LINES);
        tokio::spawn(async move {
            let mut from = tokio::io::BufReader::new(from);
            loop {
                let mut line = Vec::new();
                match from.read_until(b'\n', &mut line).await {
                    Ok(0) | Err(_) => return,
                    Ok(_) if line.len() > wire::MOST_LINE => return,
                    Ok(_) => {
                        if send.send(line).await.is_err() {
                            return;
                        }
                    }
                }
            }
        });
        Ok(Self {
            _child: child,
            to,
            lines,
            unsent: None,
        })
    }

    /// Whether its `imux channel` ended (the session gone): one to start
    /// again.
    #[must_use]
    pub fn ended(&self) -> bool {
        self.unsent.is_none() && self.lines.is_closed() && self.lines.is_empty()
    }
}

/// A channel line's topic, borrowed from the line where it can be.
#[derive(serde::Deserialize)]
struct Topic<'a> {
    #[serde(borrow)]
    topic: std::borrow::Cow<'a, str>,
}

/// How long a stream opened on a peer waits for it: to open, to take
/// the header, to answer. A call's own request has as long.
const PEER_WAIT: Duration = Duration::from_secs(30);

/// How long a peer has to say what a stream it opened is for.
const HEADER_WAIT: Duration = Duration::from_secs(10);

/// `work` (a wait on a peer, `what`), given up at `deadline`: every wait
/// on a peer has a deadline of its own, never none (a peer that never
/// answers held a stream open, and its asker, for ever).
async fn within<T>(
    deadline: Duration,
    what: &str,
    work: impl std::future::Future<Output = T>,
) -> Result<T, String> {
    tokio::time::timeout(deadline, work)
        .await
        .map_err(|_| format!("{what}: no answer in {}s", deadline.as_secs()))
}

/// Bridges a channel's `stream` and `child` (`imux channel`) until either
/// ends: what the session publishes goes to the peer as it is; each line
/// the peer sends is published only when its topic is one of `publish`
/// (the peer's own grant here), past [`wire::MOST_LINE`] the channel
/// ends.
///
/// # Errors
/// When either side fails.
pub async fn bridge(
    held: &mut Held,
    stream: Stream,
    publish: &[String],
    half_closed_ends: bool,
) -> Result<(), String> {
    use futures::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::io::AsyncWriteExt as _;
    let (reader, mut writer) = stream.split();
    let Held {
        to, lines, unsent, ..
    } = held;
    let inbound = async {
        let mut reader = futures::io::BufReader::new(reader);
        let mut line = Vec::new();
        loop {
            if wire::line(&mut reader, &mut line)
                .await
                .map_err(|err| err.to_string())?
                .is_none()
            {
                return Ok::<(), String>(());
            }
            // Only its topic read: no tree built of a line up to a MiB.
            let topic = serde_json::from_slice::<Topic<'_>>(&line)
                .ok()
                .map(|message| message.topic.into_owned());
            // Not its to publish here: dropped, the channel kept.
            if topic.is_some_and(|topic| {
                publish
                    .iter()
                    .any(|allowed| imux_kernel::matches(allowed, &topic))
            }) {
                // Ended as a line, so the next link's first is not glued
                // to a last one sent without its newline.
                if !line.ends_with(b"\n") {
                    line.push(b'\n');
                }
                to.write_all(&line).await.map_err(|err| err.to_string())?;
                to.flush().await.map_err(|err| err.to_string())?;
            }
        }
    };
    let outbound = async {
        loop {
            // The line a link that ended was sending, first: kept until
            // it is written whole.
            if unsent.is_none() {
                *unsent = lines.recv().await;
            }
            let Some(line) = unsent.as_deref() else {
                return Ok::<(), String>(());
            };
            writer
                .write_all(line)
                .await
                .map_err(|err| err.to_string())?;
            writer.flush().await.map_err(|err| err.to_string())?;
            *unsent = None;
        }
    };
    // Either way ending ends this link; the session's side is the
    // caller's, kept for the next. Serving a peer's channel, its writing
    // half closed (`imux mesh channel < /dev/null`) leaves what the
    // session publishes going to it, as the opener reads on.
    let ended = {
        tokio::pin!(outbound);
        tokio::select! {
            ended = inbound => match ended {
                Ok(()) if !half_closed_ends => outbound.await,
                ended => ended,
            },
            ended = &mut outbound => ended,
        }
    };
    let _ = writer.close().await;
    ended
}

/// Answers a stream refused, saying why, and closes it.
fn refuse(mut stream: Stream, why: String) {
    tokio::spawn(async move {
        let _ = wire::send(
            &mut stream,
            &Response {
                ok: false,
                result: why,
            },
        )
        .await;
        let _ = futures::AsyncWriteExt::close(&mut stream).await;
    });
}

/// How long a run waits for its pane's output and events to be read
/// before its program is started: past it, not started.
const ATTACH_WAIT: Duration = Duration::from_secs(5);

/// How long a run waits for its peer's [`wire::GO`] once answered: past
/// it, or the peer gone, its program is never started.
const GO_WAIT: Duration = Duration::from_secs(10);

/// How often a run's peer is sent an empty frame while nothing else goes
/// to it (the first as its program starts): a peer gone is found within
/// it, whatever the program does, and the peer finds a node that stopped
/// answering ([`crate::remote`]'s wait, three of these).
pub(crate) const RUN_KEEPALIVE: Duration = Duration::from_secs(5);

/// The size a run asks for, `[rows, cols]`, as a pane takes it (rows
/// 1 to 1000, columns 2 to 1000): none when it says none (a terminal
/// whose size is not known says 0).
fn run_size(size: Option<&Value>) -> Option<Value> {
    let size = size?.as_array()?;
    let (rows, cols) = (size.first()?.as_u64()?, size.get(1)?.as_u64()?);
    (rows > 0 && cols > 0).then(|| json!([rows.clamp(1, 1000), cols.clamp(2, 1000)]))
}

/// A task aborted when this is dropped: what a run spawned ends with it.
struct Aborting(tokio::task::JoinHandle<()>);

impl Drop for Aborting {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A peer's run ([`wire::RUN`]), done here: its pane opened, read, started,
/// its output and exit sent back as frames, what it types typed, and the
/// pane closed at the end, however it ends.
struct Ran {
    /// The session, called with the peer's role.
    local: mpsc::Sender<Local>,
    /// Told of the pane opened, the peer's from then.
    told: mpsc::Sender<Opened>,
    peer: PeerId,
    role: Role,
    imux: PathBuf,
    session: String,
    /// The peer's typing allowance, what `--tty` input is charged to.
    typing: Option<crate::guard::Typing>,
    tty: bool,
    /// Whether its program waits for the peer's [`wire::GO`].
    go: bool,
}

impl Ran {
    /// Calls `method` of the session, as the peer.
    async fn call(&self, method: &str, params: Value) -> Answer {
        let (reply, answer) = oneshot::channel();
        self.local
            .send(Local::Call {
                method: method.to_owned(),
                params,
                role: self.role,
                reply,
            })
            .await
            .map_err(|_| "the session is gone".to_owned())?;
        answer
            .await
            .unwrap_or_else(|_| Err("the session is gone".to_owned()))
    }

    /// `imux stream` of the pane's stream `name`: read, or written to
    /// when `send`. Its `output` is read whole ([`OUTPUT_WHOLE`]).
    fn stream(&self, pane: u64, name: &str, send: bool) -> Result<tokio::process::Child, String> {
        let mut command = tokio::process::Command::new(&self.imux);
        command.args(["stream", "-t", &self.session, "-p", &pane.to_string()]);
        if send {
            command.arg("--send");
        }
        command
            .arg(name)
            .stdin(if send { Stdio::piped() } else { Stdio::null() })
            .stdout(if send { Stdio::null() } else { Stdio::piped() })
            .kill_on_drop(true)
            .spawn()
            .map_err(|err| format!("{}: {err}", self.imux.display()))
    }

    /// Opens the pane with `open`, runs it to its end over `stream`, and
    /// closes it.
    async fn run(self, open: Value, stream: Stream) -> Result<(), String> {
        let opened = self.call("pane.open", open).await.and_then(|opened| {
            opened["pane"]
                .as_u64()
                .ok_or_else(|| "pane.open answered no pane".to_owned())
        });
        let pane = match opened {
            Ok(pane) => pane,
            Err(why) => {
                refuse(stream, why);
                return Ok(());
            }
        };
        let _ = self.told.send((self.peer, pane)).await;
        let ran = self.ran(pane, stream).await;
        let _ = self.call("pane.close", json!({ "pane": pane })).await;
        ran
    }

    /// Pane `pane`'s output and events read, the peer answered, then
    /// (once it says [`wire::GO`], when it is to) its program started
    /// and run over `stream`. The answer goes before the program starts:
    /// a peer that never has it never runs it.
    async fn ran(&self, pane: u64, mut stream: Stream) -> Result<(), String> {
        let mut started = match self.attach(pane).await {
            Ok(started) => started,
            Err(why) => {
                refuse(stream, why);
                return Ok(());
            }
        };
        wire::send(
            &mut stream,
            &Response {
                ok: true,
                result: json!({ "pane": pane }).to_string(),
            },
        )
        .await
        .map_err(|err| {
            format!("pane {pane}: the peer went before its answer: not started ({err})")
        })?;
        if self.go {
            let said = within(GO_WAIT, "a run's go", wire::frame(&mut stream)).await;
            if !matches!(said, Ok(Ok(Some((wire::GO, _))))) {
                return Err(format!(
                    "pane {pane}: the peer went before it said go: not started"
                ));
            }
        }
        let mut gate = self.stream(pane, "gate", true)?;
        if let Some(mut opening) = gate.stdin.take() {
            use tokio::io::AsyncWriteExt as _;
            opening
                .write_all(b"go\n")
                .await
                .map_err(|err| err.to_string())?;
        }
        let _ = gate.wait().await;
        if self.tty {
            started.input = Some(self.stream(pane, "input", true)?);
        }
        self.pipe(pane, stream, started).await
    }

    /// Pane `pane`'s output and events read (asked of the session here,
    /// so no peer waits a call a look), its program not started yet.
    async fn attach(&self, pane: u64) -> Result<RunStarted, String> {
        let output = self.stream(pane, OUTPUT_WHOLE, false)?;
        let events = self.stream(pane, "events", false)?;
        let since = Instant::now();
        loop {
            let open = self.call("pane.streams", json!({ "pane": pane })).await?;
            let reading = |name: &str| {
                open["open"].as_array().is_some_and(|open| {
                    open.iter().any(|stream| {
                        stream["stream"] == name && stream["readers"].as_u64().unwrap_or(0) > 0
                    })
                })
            };
            if reading("output") && reading("events") {
                break;
            }
            if since.elapsed() >= ATTACH_WAIT {
                return Err(format!(
                    "pane {pane}'s output was not read in time: not started"
                ));
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(RunStarted {
            output,
            events,
            input: None,
        })
    }

    /// Its exit code, from `events`; the pane closed after it, which ends
    /// its output once all of it is read.
    fn exit_of(&self, pane: u64, events: tokio::process::ChildStdout) -> oneshot::Receiver<i64> {
        use tokio::io::AsyncBufReadExt as _;
        let (exited, code) = oneshot::channel();
        let (local, role) = (self.local.clone(), self.role);
        tokio::spawn(async move {
            let mut lines = tokio::io::BufReader::new(events).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let said: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                if said["event"] == "exit" {
                    let _ = exited.send(said["code"].as_i64().unwrap_or(1));
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    let (reply, _) = oneshot::channel();
                    let close = Local::Call {
                        method: "pane.close".to_owned(),
                        params: json!({ "pane": pane }),
                        role,
                        reply,
                    };
                    let _ = local.send(close).await;
                    return;
                }
            }
        });
        code
    }

    /// The peer's side, `back`: what it types into `input`, at its typing
    /// rate, and its terminal's size as it changes, pane `pane` sized to
    /// it. Told when it ends (closed or reset): the peer gone. The task
    /// is the caller's: it ends with the run, however long a typing
    /// charge it waits out, the stream's half with it.
    fn hear(
        &self,
        pane: u64,
        mut back: futures::io::ReadHalf<Stream>,
        mut input: Option<tokio::process::ChildStdin>,
    ) -> (oneshot::Receiver<()>, Aborting) {
        use tokio::io::AsyncWriteExt as _;
        let (gone, went) = oneshot::channel();
        let typing = self.typing.clone();
        let (local, role, tty) = (self.local.clone(), self.role, self.tty);
        let task = tokio::spawn(async move {
            // Sizes a while apart at most (a window dragged is many): a
            // flood of them never fills the session's queue other peers
            // wait in.
            const SIZES_APART: std::time::Duration = std::time::Duration::from_millis(50);
            let mut sized: Option<std::time::Instant> = None;
            while let Ok(Some((tag, bytes))) = wire::frame(&mut back).await {
                if tag == wire::SIZE {
                    if let Some(wait) = sized.map(|at| SIZES_APART.saturating_sub(at.elapsed()))
                        && !wait.is_zero()
                    {
                        tokio::time::sleep(wait).await;
                    }
                    sized = Some(std::time::Instant::now());
                    // Only a run's with a terminal; its answer not waited
                    // for, so typing goes on as it is sized.
                    let size = serde_json::from_slice(&bytes).ok();
                    if let (true, Some(size)) = (tty, run_size(size.as_ref())) {
                        let (reply, _) = oneshot::channel();
                        let resize = Local::Call {
                            method: "pane.resize".to_owned(),
                            params: json!({ "pane": pane, "size": size }),
                            role,
                            reply,
                        };
                        let _ = local.send(resize).await;
                    }
                    continue;
                }
                let (wire::INPUT, Some(to), Some(typing)) = (tag, input.as_mut(), typing.as_ref())
                else {
                    continue;
                };
                let wait = typing.charge(bytes.len(), now_ms());
                if !wait.is_zero() {
                    tokio::time::sleep(wait).await;
                }
                if to.write_all(&bytes).await.is_err() {
                    break;
                }
            }
            let _ = gone.send(());
        });
        (went, Aborting(task))
    }

    /// The peer is gone: its pane closed now (its output then read to its
    /// end, sent nowhere). The one way a run takes its peer gone.
    async fn peer_gone(&self, pane: u64) -> bool {
        let _ = self.call("pane.close", json!({ "pane": pane })).await;
        true
    }

    /// Pane `pane`, started, and `stream`: its output sent as it comes,
    /// then its exit; the pane closed at once if the peer goes (its side
    /// ended, or a frame to it failing: an empty one every
    /// [`RUN_KEEPALIVE`] finds it gone however quiet the program is).
    async fn pipe(&self, pane: u64, stream: Stream, mut started: RunStarted) -> Result<(), String> {
        use futures::AsyncWriteExt as _;
        use tokio::io::AsyncReadExt as _;
        let (back, mut to) = futures::AsyncReadExt::split(stream);
        let code = self.exit_of(pane, started.events.stdout.take().ok_or("no events")?);
        let input = started.input.as_mut().and_then(|input| input.stdin.take());
        let (mut went, _hearing) = self.hear(pane, back, input);
        let mut from = started.output.stdout.take().ok_or("no output")?;
        let mut buffer = vec![0; 16 * 1024];
        // The first at once: the peer told it is kept alive, so it may
        // give up on a node that says nothing for a while.
        let mut keepalive = tokio::time::interval(RUN_KEEPALIVE);
        let mut gone = false;
        loop {
            tokio::select! {
                read = from.read(&mut buffer) => {
                    let read = read.map_err(|err| err.to_string())?;
                    if read == 0 {
                        break;
                    }
                    if !gone && wire::send_frame(&mut to, wire::OUTPUT, &buffer[..read]).await.is_err() {
                        gone = self.peer_gone(pane).await;
                    }
                    keepalive.reset();
                }
                _ = &mut went, if !gone => gone = self.peer_gone(pane).await,
                _ = keepalive.tick(), if !gone => {
                    if wire::send_frame(&mut to, wire::OUTPUT, &[]).await.is_err() {
                        gone = self.peer_gone(pane).await;
                    }
                }
            }
        }
        if !gone {
            let exit = json!({ "code": code.await.ok() }).to_string();
            let _ = wire::send_frame(&mut to, wire::EXIT, exit.as_bytes()).await;
            let _ = to.close().await;
        }
        Ok(())
    }
}

/// How a run reads its pane's output: all of it, the program held back
/// while the peer is behind, never a chunk missed (imux's `:wait`).
const OUTPUT_WHOLE: &str = "output:wait";

/// A run's pane started: its readers, and its input for a tty.
struct RunStarted {
    output: tokio::process::Child,
    events: tokio::process::Child,
    input: Option<tokio::process::Child>,
}

/// Pipes pane `pane`'s stream `kind` of session `session` and a peer's
/// `stream`, through `imux stream`: output and events to the peer; input
/// from it, each chunk charged to its `typing` allowance (shared with its
/// typed calls and its other streams).
async fn pipe(
    imux: &Path,
    session: &str,
    pane: Option<u64>,
    kind: &str,
    typing: crate::guard::Typing,
    mut stream: Stream,
) -> Result<(), String> {
    use futures::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut command = tokio::process::Command::new(imux);
    command.args(["stream", "-t", session]);
    if let Some(pane) = pane {
        command.args(["-p", &pane.to_string()]);
    }
    let input = matches!(kind, "input" | "gate");
    if input {
        command.arg("--send");
    }
    command
        .arg(kind)
        .stdin(if input { Stdio::piped() } else { Stdio::null() })
        .stdout(if input { Stdio::null() } else { Stdio::piped() })
        .kill_on_drop(true);
    let mut child = command
        .spawn()
        .map_err(|err| format!("{}: {err}", imux.display()))?;
    wire::send(
        &mut stream,
        &Response {
            ok: true,
            result: "{}".to_owned(),
        },
    )
    .await
    .map_err(|err| err.to_string())?;
    let mut buffer = vec![0; 16 * 1024];
    if input {
        let mut to = child.stdin.take().ok_or("no way into the stream")?;
        loop {
            let read = stream
                .read(&mut buffer)
                .await
                .map_err(|err| err.to_string())?;
            if read == 0 {
                break;
            }
            let wait = typing.charge(read, now_ms());
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
            to.write_all(&buffer[..read])
                .await
                .map_err(|err| err.to_string())?;
        }
        drop(to);
        let _ = child.wait().await;
        // Closed once the pane has it: the peer waits for this, so its
        // last bytes are known taken before it goes.
        let _ = stream.close().await;
    } else {
        let mut from = child.stdout.take().ok_or("no way out of the stream")?;
        // The peer's side is watched as well as the pane's: a peer that
        // goes (its side closed or reset) lets the pane's stream go at
        // once, not at the pane's next write, which an idle pane may
        // never make. A reader keeps its side open while it reads; what
        // it sends on it is not heard.
        let (mut back, mut to) = futures::AsyncReadExt::split(stream);
        let mut heard = [0; 64];
        loop {
            tokio::select! {
                read = from.read(&mut buffer) => {
                    let read = read.map_err(|err| err.to_string())?;
                    if read == 0 {
                        break;
                    }
                    // The peer gone: the pane's stream is let go.
                    to.write_all(&buffer[..read])
                        .await
                        .map_err(|err| err.to_string())?;
                }
                gone = back.read(&mut heard) => {
                    if !matches!(gone, Ok(read) if read > 0) {
                        return Ok(());
                    }
                }
            }
        }
        let _ = to.close().await;
    }
    Ok(())
}

/// Whether a revocation list taken is kept in the state folder: one
/// told (by a person, a peer), yes; one read again at the start (from
/// mesh.toml, or kept before), no.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Keep {
    Yes,
    No,
}

/// The peers as they are: `file`'s, and those `admitted` by a
/// certificate still good at `now_s` (seconds), none barred (`bars`:
/// revoked here or by the CA, the file's peers too); one entry a key. A
/// key both name has the narrower of the two (the lower role; `open`,
/// `sessions` and `publish` as both allow; the sooner end), under the
/// file's name: a certificate adds a peer, never widens one the file
/// holds. One admitted under a name the file gives another key is named
/// apart (`alice@x1y2z3`).
fn effective(
    file: &Config,
    admitted: &BTreeMap<PeerId, (String, crate::config::Peer)>,
    bars: &dyn Fn(&PeerId) -> bool,
    now_s: u64,
) -> Config {
    let mut config = without(file.clone(), bars);
    for (id, (name, granted)) in admitted {
        if bars(id) || granted.until.is_some_and(|until| now_s > until) {
            continue;
        }
        if let Some(known) = config.peers.values_mut().find(|known| known.id == *id) {
            narrow(known, granted);
            continue;
        }
        let mut name = name.clone();
        if config.peers.contains_key(&name) {
            let key = id.to_string();
            name = format!("{name}@{}", &key[key.len().saturating_sub(6)..]);
        }
        config.peers.insert(name, granted.clone());
    }
    config
}

/// `file` with its peers' keys handed over: a peer known by a key that
/// handed over (`handed`, in the order taken, so one handed over again
/// is followed) is known by the new key, under its name, with all it
/// was let do; the old key let in beside it, named apart, while the
/// handover lasts and the new key has not been `seen` connected.
/// A handover from or to a key barred here is no handover: revoking a
/// key revokes what it handed over to (a stolen key cannot move itself
/// out of reach), and a peer whose old key is barred goes with it.
fn handed_over(
    mut file: Config,
    handed: &[crate::handover::Handover],
    seen: &HashSet<PeerId>,
    bars: &dyn Fn(&PeerId) -> bool,
    now_s: u64,
) -> Config {
    for handover in handed {
        // Its new key barred: the peer goes, never back to the old key
        // (a key stolen hands over to the thief's; a machine let go held
        // both).
        if bars(&handover.new) {
            file.peers.retain(|_, peer| peer.id != handover.old);
            continue;
        }
        if bars(&handover.old) {
            continue;
        }
        let Some(name) = file
            .peers
            .iter()
            .find(|(_, peer)| peer.id == handover.old)
            .map(|(name, _)| name.clone())
        else {
            continue;
        };
        if file.peers.values().any(|peer| peer.id == handover.new) {
            continue;
        }
        let Some(peer) = file.peers.get_mut(&name) else {
            continue;
        };
        let old = peer.clone();
        peer.id = handover.new;
        if handover.lasting(now_s) && !seen.contains(&handover.new) {
            let key = handover.old.to_string();
            file.peers.insert(
                format!("{name}@{}", &key[key.len().saturating_sub(6)..]),
                old,
            );
        }
    }
    file
}

/// What ends the old key's grace beside a handover's new one.
#[derive(Default)]
struct HandedSeen {
    /// The new keys seen connected: the old key let in beside each no
    /// more.
    keys: HashSet<PeerId>,
    /// How many handovers still let their old key in, as last made
    /// ([`Node::expire`]): fewer now, a grace ended, the peers made again.
    lasting: usize,
}

/// An admitted peer's chain, as held to end it: its certificates'
/// serials and keys, the peer's own first.
#[derive(Debug, Clone, Default)]
struct Chain {
    serials: Vec<Vec<u8>>,
    keys: Vec<PeerId>,
}

/// This node's own key handed over, while it runs the old one.
struct Handing {
    /// The handover.
    text: String,
    /// Its new key.
    new: PeerId,
    /// The peers that took it, by name.
    took: std::collections::BTreeSet<String>,
    /// The peers that did not, and why: asked again as each connects.
    refused: BTreeMap<String, String>,
    /// The peers being asked.
    asking: HashSet<String>,
}

/// A peer's answer to the handover: its name, the answer.
type HandingAnswer = std::pin::Pin<Box<dyn std::future::Future<Output = (String, Answer)> + Send>>;

/// `known` narrowed to what `granted` allows too.
fn narrow(known: &mut crate::config::Peer, granted: &crate::config::Peer) {
    fn both(a: Option<&Vec<String>>, b: Option<&Vec<String>>) -> Option<Vec<String>> {
        match (a, b) {
            (Some(a), Some(b)) => Some(a.iter().filter(|item| b.contains(item)).cloned().collect()),
            (Some(one), None) | (None, Some(one)) => Some(one.clone()),
            (None, None) => None,
        }
    }
    known.role = known.role.min(granted.role);
    known.open = both(known.open.as_ref(), granted.open.as_ref());
    known.sessions = both(known.sessions.as_ref(), granted.sessions.as_ref());
    known
        .publish
        .retain(|topic| granted.publish.contains(topic));
    known.until = match (known.until, granted.until) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (one, other) => one.or(other),
    };
}

/// `config` without the peers `revoked`, as peers, bootstrap nodes or
/// relays.
fn without(mut config: Config, barred: impl Fn(&PeerId) -> bool) -> Config {
    config.peers.retain(|_, peer| !barred(&peer.id));
    config.bootstrap.retain(|(id, _)| !barred(id));
    config.relays.retain(|(id, _)| !barred(id));
    config
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transfer_is_listed_with_how_far_it_is_until_it_ends() {
        let going = Going::default();
        let row = going.start(json!({ "peer": "laptop", "op": "get" }));
        let tally = row.tally();
        assert_eq!(going.said()["transfers"][0]["done"], 0);
        (tally.tell_for_tests())(40, 100);
        let said = going.said();
        assert_eq!(said["transfers"][0]["peer"], "laptop", "{said}");
        assert_eq!(
            (
                said["transfers"][0]["done"].as_u64(),
                said["transfers"][0]["total"].as_u64()
            ),
            (Some(40), Some(100))
        );
        drop(row);
        assert_eq!(going.said()["transfers"], json!([]));
    }

    #[test]
    fn a_peers_streams_are_counted_and_given_back_when_they_end() {
        let streams = Counts::new("streams");
        let (one, two) = (PeerId::random(), PeerId::random());
        let held: Vec<Counted> = (0..MOST_STREAMS)
            .map(|_| streams.take(one, MOST_STREAMS))
            .collect::<Result<_, _>>()
            .unwrap_or_default();
        assert_eq!(held.len(), MOST_STREAMS);
        assert!(streams.take(one, MOST_STREAMS).is_err(), "past its most");
        // Another peer's are its own.
        assert!(streams.take(two, MOST_STREAMS).is_ok());
        drop(held);
        assert_eq!(streams.of(&one), 0);
        assert!(streams.take(one, MOST_STREAMS).is_ok());
    }

    #[tokio::test]
    async fn a_peers_channels_are_held_to_their_most_and_short_ones_let_go_at_once() {
        let channels = Channels::default();
        let (one, two) = (PeerId::random(), PeerId::random());
        let key = |peer: PeerId, n: usize| (peer, vec![format!("t{n}")]);
        for n in 0..MOST_CHANNELS {
            assert!(channels.link(&key(one, n)).is_ok());
        }
        let refused = channels.link(&key(one, MOST_CHANNELS)).err();
        assert!(refused.is_some_and(|why| why.contains("busy")));
        // One it has: linked again. Another peer: its own most.
        assert!(channels.link(&key(one, 0)).is_ok());
        assert!(channels.link(&key(two, 0)).is_ok());
        // A first link that lasted no time: its side let go at once,
        // room made for another.
        channels.ended(key(one, 1), 1, Duration::from_millis(10));
        assert!(channels.link(&key(one, MOST_CHANNELS)).is_ok());
        // One that lasted, or a later link: kept for the grace.
        channels.ended(key(one, 2), 1, Duration::from_secs(5));
        channels.ended(key(one, 0), 2, Duration::from_millis(10));
        assert!(channels.link(&key(one, MOST_CHANNELS + 1)).is_err());
    }

    #[test]
    fn the_audit_log_is_moved_aside_past_its_most() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("imux-audit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("audit.log");
        let mut audit = Audit::open_most(Some(&path), 300)?;
        for n in 0..20 {
            audit.write(&json!({ "n": n, "status": "ok: a line of some length" }));
        }
        let size = |name: &str| std::fs::metadata(dir.join(name)).map_or(0, |meta| meta.len());
        let (now, before) = (size("audit.log"), size("audit.log.1"));
        let last = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(now <= 300 && before > 300, "{now} {before}");
        assert!(last.contains("\"n\":19"), "{last}");
        Ok(())
    }

    #[test]
    fn nodes_sharing_the_audit_log_lose_no_line_when_one_moves_it_aside() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("imux-audit-two-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("audit.log");
        // One writes much, moving the log aside again and again; the
        // other little, never past the most by its own lines.
        let mut busy = Audit::open_most(Some(&path), 2000)?;
        let mut quiet = Audit::open_most(Some(&path), 2000)?;
        quiet.write(&json!({ "quiet": "first" }));
        for n in 0..200 {
            busy.write(&json!({ "busy": n, "status": "ok: a line of some length" }));
        }
        // Its file moved aside, and that one away, many times since.
        quiet.write(&json!({ "quiet": "last" }));
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
        let (now, before) = (read("audit.log"), read("audit.log.1"));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            now.contains(r#""quiet":"last""#),
            "the quiet one's last line is in the log: {now}"
        );
        // Both the log and the one before it hold what was written last.
        assert!(now.contains(r#""busy":199"#) || before.contains(r#""busy":199"#));
        assert!(
            now.len() + before.len() < 6000,
            "{} {}",
            now.len(),
            before.len()
        );
        Ok(())
    }

    #[test]
    fn a_stranger_refused_again_and_again_is_a_line_a_while() -> Result<(), String> {
        let mut audit = Audit::open(None)?;
        let stranger = Keypair::generate_ed25519().public().to_peer_id();
        assert_eq!(audit.refusal(stranger, "admit"), Some(0));
        for _ in 0..100 {
            assert_eq!(audit.refusal(stranger, "admit"), None);
        }
        // New keys each time: only so many a while.
        let written = (0..100)
            .filter(|_| {
                audit
                    .refusal(Keypair::generate_ed25519().public().to_peer_id(), "admit")
                    .is_some()
            })
            .count();
        assert_eq!(written, usize::try_from(REFUSALS.1).unwrap_or(0) - 1);
        Ok(())
    }

    #[test]
    fn a_run_s_size_is_one_a_pane_takes_or_none() {
        assert_eq!(run_size(Some(&json!([0, 0]))), None);
        assert_eq!(run_size(Some(&json!("big"))), None);
        assert_eq!(run_size(None), None);
        assert_eq!(run_size(Some(&json!([24, 80]))), Some(json!([24, 80])));
        assert_eq!(run_size(Some(&json!([3000, 1]))), Some(json!([1000, 2])));
    }

    #[test]
    fn of_many_addresses_told_those_reached_are_kept_first() {
        let addr = |text: &str| -> Multiaddr { text.parse().unwrap_or_else(|err| panic!("{err}")) };
        // Forty made up (a host of many interfaces), and two that reach it,
        // told last (a set's order: anywhere).
        let mut told: Vec<Multiaddr> = (0..40)
            .map(|n| addr(&format!("/ip4/10.9.0.{n}/udp/4001/quic-v1")))
            .collect();
        let from = addr("/ip4/127.0.0.1/udp/5000/quic-v1");
        let public = addr("/ip4/8.8.4.4/udp/4001/quic-v1");
        let link = addr("/ip4/169.254.1.1/udp/4001/quic-v1");
        let held = addr("/ip6/fd00::1/udp/4001/quic-v1");
        told.extend([
            link.clone(),
            held.clone(),
            public.clone(),
            from.clone(),
            from.clone(),
        ]);
        let kept = heard_kept(
            told,
            std::slice::from_ref(&from),
            std::slice::from_ref(&held),
        );
        assert_eq!(kept.len(), MOST_HEARD);
        assert_eq!(
            kept[..3],
            [from, held, public],
            "connected from, held, public"
        );
        assert!(!kept.contains(&link), "link-local last, cut");
        assert_eq!(reach_rank(&addr("/dns4/example.com/tcp/1")), 0);
        assert_eq!(reach_rank(&addr("/ip6/::1/tcp/1")), 2);
        assert_eq!(reach_rank(&addr("/ip6/fe80::1/tcp/1")), 3);
    }

    fn granted(peer: PeerId, role: Option<Role>, open: Option<Vec<String>>) -> crate::config::Peer {
        crate::config::Peer {
            id: peer,
            role,
            addrs: Vec::new(),
            rate: crate::config::RATE,
            burst: crate::config::BURST,
            reads: crate::config::RATE * crate::config::READS,
            reads_burst: crate::config::BURST * crate::config::READS,
            sessions: None,
            open,
            typing: crate::config::TYPING,
            publish: Vec::new(),
            channels: Vec::new(),
            tags: Vec::new(),
            until: Some(100),
        }
    }

    /// A key handed over to, revoked: its peer gone, never let back in
    /// by the key it was handed over from (stolen, or on the machine let
    /// go too).
    #[test]
    fn a_peer_whose_new_key_is_revoked_is_not_let_in_by_its_old_one() {
        let [k0, k1, k2] = [(); 3].map(|()| Keypair::generate_ed25519().public().to_peer_id());
        let file = Config::parse(&format!("[peer.bob]\nid = \"{k0}\"\nrole = \"operator\"\n"))
            .unwrap_or_else(|err| panic!("{err}"));
        let handed = [
            crate::handover::Handover {
                old: k0,
                new: k1,
                at_s: 0,
            },
            crate::handover::Handover {
                old: k1,
                new: k2,
                at_s: 0,
            },
        ];
        let seen = HashSet::new();
        let now_s = 30 * 24 * 3600;
        let bob = |bars: &dyn Fn(&PeerId) -> bool| {
            handed_over(file.clone(), &handed, &seen, bars, now_s)
                .peers
                .values()
                .map(|peer| peer.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(bob(&|_| false), vec![k2]);
        assert_eq!(bob(&|key| *key == k2), Vec::<PeerId>::new());
        assert_eq!(bob(&|key| *key == k1), Vec::<PeerId>::new());
        // Its first key revoked: no handover from it; the key, barred,
        // is let in by nothing (`without`).
        assert_eq!(bob(&|key| *key == k0), vec![k0]);
    }

    #[test]
    fn a_certificate_adds_a_peer_and_never_widens_one_the_file_holds() {
        let alice = Keypair::generate_ed25519().public().to_peer_id();
        let other = Keypair::generate_ed25519().public().to_peer_id();
        let file = Config::parse(&format!(
            "[peer.alice]\nid = \"{alice}\"\nrole = \"operator\"\nopen = [\"make test\"]\n"
        ))
        .unwrap_or_else(|err| panic!("{err}"));
        let mut admitted = BTreeMap::new();
        // Her key, granted more: held to the file's narrower grant.
        admitted.insert(
            alice,
            ("zed".to_owned(), granted(alice, Some(Role::Admin), None)),
        );
        // Another key under her name: named apart.
        admitted.insert(
            other,
            ("alice".to_owned(), granted(other, Some(Role::Viewer), None)),
        );
        let gate = Gate::new(true);
        let bars = |id: &PeerId| gate.bars(id);
        let config = effective(&file, &admitted, &bars, 50);
        assert_eq!(config.peers.len(), 2, "one entry a key");
        let held = &config.peers["alice"];
        assert_eq!(held.role, Some(Role::Operator));
        assert_eq!(held.open.as_deref(), Some(&["make test".to_owned()][..]));
        assert_eq!(held.until, Some(100));
        let apart = config.peers.keys().find(|name| name.starts_with("alice@"));
        assert!(apart.is_some(), "{:?}", config.peers.keys());
        // A reload (the file without her) keeps her certificate's grant.
        let config = effective(&Config::parse("").unwrap_or_default(), &admitted, &bars, 50);
        assert_eq!(config.name_of(&alice), Some("zed"));
        // Barred (revoked here, or by the CA, by key or a certificate she
        // held): gone, the file's peer too, whatever grants her.
        gate.bar(alice);
        assert_eq!(effective(&file, &admitted, &bars, 50).name_of(&alice), None);
        let other_bars = |_: &PeerId| false;
        // Its certificate's time up: the grant gone, the file's stands.
        let late = effective(
            &Config::parse("").unwrap_or_default(),
            &admitted,
            &other_bars,
            101,
        );
        assert!(late.peers.is_empty(), "expired: {:?}", late.peers.keys());
    }
}
