//! A node: the swarm (QUIC, and TCP with Noise and Yamux), the allow
//! list that closes a stranger's connection before it says anything,
//! the guard each request passes, and the session's methods called for
//! the peers it lets through.

use std::collections::HashMap;
use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use futures::stream::FuturesUnordered;
use imux_kernel::Role;
use libp2p::Transport as _;
use libp2p::identity::Keypair;
use libp2p::multiaddr::Protocol;
use libp2p::pnet::PnetConfig;
use libp2p::request_response::{self, OutboundRequestId, ProtocolSupport, ResponseChannel};
use libp2p::swarm::behaviour::toggle::Toggle;
use libp2p::swarm::{NetworkBehaviour, SwarmEvent};
use libp2p::{
    Multiaddr, PeerId, StreamProtocol, Swarm, allow_block_list, connection_limits, dcutr, identify,
    kad, mdns, noise, relay, tcp, yamux,
};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::config::Config;
use crate::guard::Guard;
use crate::wire::{self, Codec, Request, Response};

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
    /// Open stream `kind` (`output`, `events`, `input`) of pane `pane`
    /// (the focused one, when none) on node `node`.
    Open {
        /// The node.
        node: String,
        /// The stream.
        kind: String,
        /// The pane.
        pane: Option<u64>,
        /// Where the stream goes, open, or why not.
        reply: oneshot::Sender<Result<libp2p::Stream, String>>,
    },
    /// Pane `pane` closed: no peer's any longer.
    Closed {
        /// The pane.
        pane: u64,
    },
    /// The peers, and which are connected.
    Peers {
        /// Where the answer goes.
        reply: oneshot::Sender<Value>,
    },
}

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
    /// A peer typed into a pane: shown, so a person watching sees who.
    Typed {
        /// The peer's name.
        peer: String,
        /// The pane.
        pane: Value,
    },
}

/// The audit log: a JSON line for each request answered (who, what
/// method, what pane, how it went; never what was typed or read).
#[derive(Debug)]
pub struct Audit {
    file: Option<File>,
}

impl Audit {
    /// The log at `path`, appended to (made only its owner may read);
    /// none, nothing is written.
    pub fn open(path: Option<&Path>) -> Result<Self, String> {
        let Some(path) = path else {
            return Ok(Self { file: None });
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
        }
        let mut options = std::fs::OpenOptions::new();
        options.append(true).create(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options
            .open(path)
            .map_err(|err| format!("{}: {err}", path.display()))?;
        Ok(Self { file: Some(file) })
    }

    fn write(&mut self, entry: &Value) {
        if let Some(file) = &mut self.file {
            // The log is not worth stopping for: a full disk shows here.
            if let Err(err) = writeln!(file, "{entry}") {
                eprintln!("imux-mesh: the audit log: {err}");
            }
        }
    }
}

#[derive(NetworkBehaviour)]
struct Behaviour {
    /// Peers not on the allow list: their connections closed at once.
    allowed: allow_block_list::Behaviour<allow_block_list::AllowedPeers>,
    limits: connection_limits::Behaviour,
    calls: request_response::Behaviour<Codec>,
    streams: libp2p_stream::Behaviour,
    /// Its listen addresses, told to peers (and theirs heard), for
    /// Kademlia.
    identify: identify::Behaviour,
    /// Peers found by ID through the bootstrap nodes.
    kad: kad::Behaviour<kad::store::MemoryStore>,
    /// Reached through relays, when behind NAT.
    relay_client: relay::client::Behaviour,
    /// A connection through a relay made direct, when it can be.
    dcutr: dcutr::Behaviour,
    /// Serving as a relay (`relay = true`), for allowed peers only.
    relay: Toggle<relay::Behaviour>,
    /// Allowed peers found on the LAN (`mdns = true`).
    mdns: Toggle<mdns::tokio::Behaviour>,
}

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

/// What waits for a peer to be found.
type Pending = Box<dyn FnOnce(&mut Node) + Send>;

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
}

/// A stream a peer asked for, its header read.
type StreamAsked = (PeerId, Request, libp2p::Stream);

/// The node's swarm: QUIC and TCP, or TCP alone behind a private
/// network's key; relays reached either way.
fn swarm(config: &Config, key: Keypair) -> Result<Swarm<Behaviour>, String> {
    let (serve, mdns) = (config.relay, config.mdns);
    let behaviour = move |key: &Keypair, relay_client| behaviour(key, relay_client, serve, mdns);
    let idle =
        |swarm: libp2p::swarm::Config| swarm.with_idle_connection_timeout(Duration::from_secs(60));
    let swarm = match config.pnet {
        None => libp2p::SwarmBuilder::with_existing_identity(key)
            .with_tokio()
            .with_tcp(
                tcp::Config::default(),
                noise::Config::new,
                yamux::Config::default,
            )
            .map_err(|err| format!("tcp: {err}"))?
            .with_quic()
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

/// The node's behaviours: `serve`, a relay too; `mdns`, peers found on
/// the LAN.
fn behaviour(
    key: &Keypair,
    relay_client: relay::client::Behaviour,
    serve: bool,
    mdns: bool,
) -> Result<Behaviour, Box<dyn std::error::Error + Send + Sync>> {
    let id = key.public().to_peer_id();
    let mdns = if mdns {
        Some(mdns::tokio::Behaviour::new(mdns::Config::default(), id)?)
    } else {
        None
    };
    Ok(Behaviour {
        relay_client,
        dcutr: dcutr::Behaviour::new(id),
        relay: Toggle::from(serve.then(|| relay::Behaviour::new(id, relay_config()))),
        mdns: Toggle::from(mdns),
        identify: identify::Behaviour::new(identify::Config::new(
            "/imux/mesh/0".to_owned(),
            key.public(),
        )),
        kad: kad::Behaviour::with_config(
            key.public().to_peer_id(),
            kad::store::MemoryStore::new(key.public().to_peer_id()),
            kad::Config::new(KAD),
        ),
        allowed: allow_block_list::Behaviour::default(),
        limits: connection_limits::Behaviour::new(
            connection_limits::ConnectionLimits::default()
                .with_max_pending_incoming(Some(32))
                .with_max_established(Some(512))
                .with_max_established_per_peer(Some(4)),
        ),
        calls: request_response::Behaviour::with_codec(
            Codec,
            [(wire::PROTOCOL, ProtocolSupport::Full)],
            request_response::Config::default()
                .with_request_timeout(Duration::from_secs(30))
                .with_max_concurrent_streams(64),
        ),
        streams: libp2p_stream::Behaviour::new(),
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
type Answering =
    std::pin::Pin<Box<dyn Future<Output = (Answer, ResponseChannel<Response>, Asked)> + Send>>;

/// A node, running.
pub struct Node {
    swarm: Swarm<Behaviour>,
    config: Config,
    guard: Guard,
    local: mpsc::Sender<Local>,
    audit: Audit,
    waiting: HashMap<OutboundRequestId, oneshot::Sender<Answer>>,
    answering: FuturesUnordered<Answering>,
    here: Here,
    control: libp2p_stream::Control,
    headers: (mpsc::Sender<StreamAsked>, mpsc::Receiver<StreamAsked>),
    /// Lookups under way, by the peer looked for.
    lookups: HashMap<kad::QueryId, PeerId>,
    /// What waits for a peer to be found.
    queued: HashMap<PeerId, Vec<Pending>>,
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
        let mut swarm = swarm(&config, key)?;
        for peer in config.peers.values() {
            swarm.behaviour_mut().allowed.allow_peer(peer.id);
            for addr in &peer.addrs {
                swarm.add_peer_address(peer.id, addr.clone());
            }
        }
        for (id, addr) in &config.bootstrap {
            // It may connect (to find peers through); it calls nothing
            // unless it is a peer with a role.
            swarm.behaviour_mut().allowed.allow_peer(*id);
            swarm.behaviour_mut().kad.add_address(id, addr.clone());
            swarm.add_peer_address(*id, addr.clone());
        }
        for addr in &config.listen {
            swarm
                .listen_on(addr.clone())
                .map_err(|err| format!("listen {addr}: {err}"))?;
        }
        for (id, addr) in &config.relays {
            // Reachable through it: a reservation, kept up.
            swarm.behaviour_mut().allowed.allow_peer(*id);
            swarm.add_peer_address(*id, addr.clone());
            swarm
                .listen_on(addr.clone().with(Protocol::P2pCircuit))
                .map_err(|err| format!("relay {addr}: {err}"))?;
        }
        if !config.listen.is_empty() {
            // It answers others' lookups, as it is reachable.
            swarm.behaviour_mut().kad.set_mode(Some(kad::Mode::Server));
        }
        if !config.bootstrap.is_empty() {
            // Known to the bootstrap nodes, so others find it.
            let _ = swarm.behaviour_mut().kad.bootstrap();
        }
        // Where it listens (a port of 0 is chosen now): known before
        // anyone is told.
        let mut listening = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while listening.len() < config.listen.len() {
            match tokio::time::timeout_at(deadline, swarm.select_next_some()).await {
                Ok(SwarmEvent::NewListenAddr { address, .. }) => listening.push(address),
                Ok(SwarmEvent::ListenerError { error, .. }) => return Err(error.to_string()),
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
        let id = *swarm.local_peer_id();
        let (asks, asked) = mpsc::channel(256);
        let mut control = swarm.behaviour().streams.new_control();
        let incoming = control
            .accept(wire::STREAM)
            .map_err(|err| format!("streams: {err}"))?;
        let node = Self {
            swarm,
            guard: Guard::new(&config, &here.session),
            here,
            control,
            headers: mpsc::channel(64),
            lookups: HashMap::new(),
            queued: HashMap::new(),
            config,
            local,
            audit,
            waiting: HashMap::new(),
            answering: FuturesUnordered::new(),
        };
        tokio::spawn(node.run(asked, incoming));
        Ok(Started {
            asks,
            id,
            listening,
        })
    }

    async fn run(
        mut self,
        mut asked: mpsc::Receiver<Ask>,
        mut incoming: libp2p_stream::IncomingStreams,
    ) {
        loop {
            tokio::select! {
                Some((peer, mut stream)) = incoming.next() => {
                    // Its header, read aside: a peer slow to say it
                    // holds up nothing else, and is dropped.
                    let headers = self.headers.0.clone();
                    tokio::spawn(async move {
                        let header = tokio::time::timeout(
                            Duration::from_secs(10),
                            wire::receive::<_, Request>(&mut stream, wire::MOST_REQUEST),
                        );
                        if let Ok(Ok(request)) = header.await {
                            let _ = headers.send((peer, request, stream)).await;
                        }
                    });
                }
                Some((peer, request, stream)) = self.headers.1.recv() => {
                    self.stream_asked(peer, &request, stream);
                }
                event = self.swarm.select_next_some() => self.event(event),
                ask = asked.recv() => match ask {
                    Some(ask) => self.ask(ask),
                    None => return,
                },
                Some((answer, channel, asked)) = self.answering.next(),
                    if !self.answering.is_empty() =>
                {
                    self.answered(answer, channel, asked);
                }
            }
        }
    }

    /// The session answered a peer's request: kept, audited, sent.
    fn answered(&mut self, answer: Answer, channel: ResponseChannel<Response>, mut asked: Asked) {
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
                    let _ = self.local.try_send(Local::Typed {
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
        let _ = self
            .swarm
            .behaviour_mut()
            .calls
            .send_response(channel, response);
    }

    fn audited(&mut self, entry: Value) {
        self.audit.write(&entry);
        let _ = self.local.try_send(Local::Audited(entry));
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
            Ask::Open {
                node,
                kind,
                pane,
                reply,
            } => {
                let Some((_, peer)) = self.config.peer(&node) else {
                    let _ = reply.send(Err(format!("{node}: no such peer in mesh.toml")));
                    return;
                };
                let (peer, mut control) = (peer.id, self.control.clone());
                let header = request(&kind, &json!({ "pane": pane }), None);
                self.reach(
                    peer,
                    Box::new(move |_: &mut Self| {
                        tokio::spawn(async move {
                            let opened = async {
                                let mut stream = control
                                    .open_stream(peer, wire::STREAM)
                                    .await
                                    .map_err(|err| format!("{node}: {err}"))?;
                                wire::send(&mut stream, &header)
                                    .await
                                    .map_err(|err| format!("{node}: {err}"))?;
                                let answer: Response =
                                    wire::receive(&mut stream, wire::MOST_REQUEST)
                                        .await
                                        .map_err(|err| format!("{node}: {err}"))?;
                                if answer.ok {
                                    Ok(stream)
                                } else {
                                    Err(answer.result)
                                }
                            };
                            let _ = reply.send(opened.await);
                        });
                    }),
                );
            }
            Ask::Peers { reply } => {
                let peers: Vec<Value> = self
                    .config
                    .peers
                    .iter()
                    .map(|(name, peer)| {
                        json!({
                            "peer": name,
                            "id": peer.id.to_string(),
                            "role": peer.role.map_or("none", Role::name),
                            "addrs": peer.addrs.iter().map(ToString::to_string).collect::<Vec<_>>(),
                            "connected": self.swarm.is_connected(&peer.id),
                        })
                    })
                    .collect();
                let _ = reply.send(json!({
                    "id": self.swarm.local_peer_id().to_string(),
                    "listening": self.swarm.listeners().map(ToString::to_string).collect::<Vec<_>>(),
                    "peers": peers,
                }));
            }
        }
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
                let id = node
                    .swarm
                    .behaviour_mut()
                    .calls
                    .send_request(&peer, request);
                node.waiting.insert(id, reply);
            }),
        );
    }

    /// Does `then` once `peer` can be dialled: at once when it is
    /// connected, has an address in mesh.toml, or there is no one to ask;
    /// else after looking it up through the bootstrap nodes.
    fn reach(&mut self, peer: PeerId, then: Pending) {
        let known = self.swarm.is_connected(&peer)
            || self.config.bootstrap.is_empty()
            || self
                .config
                .peers
                .values()
                .any(|known| known.id == peer && !known.addrs.is_empty());
        if known {
            then(self);
            return;
        }
        let queue = self.queued.entry(peer).or_default();
        queue.push(then);
        if queue.len() == 1 {
            let query = self.swarm.behaviour_mut().kad.get_closest_peers(peer);
            self.lookups.insert(query, peer);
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
            .filter(|info| info.peer_id == peer)
            .flat_map(|info| info.addrs)
            .collect();
        if addrs.is_empty() && !last {
            return;
        }
        self.lookups.remove(&query);
        for addr in addrs {
            self.swarm.add_peer_address(peer, addr);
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
                for addr in info.listen_addrs {
                    self.swarm.behaviour_mut().kad.add_address(&peer_id, addr);
                }
                return;
            }
            SwarmEvent::Behaviour(BehaviourEvent::Mdns(mdns::Event::Discovered(found))) => {
                // Only peers it allows: the LAN's others are no one.
                for (peer, addr) in found {
                    if self.config.peers.values().any(|known| known.id == peer) {
                        self.swarm.add_peer_address(peer, addr.clone());
                        self.swarm.behaviour_mut().kad.add_address(&peer, addr);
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
            _ => return,
        };
        match event {
            request_response::Event::Message {
                peer,
                message:
                    request_response::Message::Request {
                        request, channel, ..
                    },
                ..
            } => self.request(peer, &request, channel),
            request_response::Event::Message {
                message:
                    request_response::Message::Response {
                        request_id,
                        response,
                    },
                ..
            } => {
                if let Some(reply) = self.waiting.remove(&request_id) {
                    let answer = if response.ok {
                        serde_json::from_str(&response.result)
                            .map_err(|err| format!("the answer: {err}"))
                    } else {
                        Err(response.result)
                    };
                    let _ = reply.send(answer);
                }
            }
            request_response::Event::OutboundFailure {
                peer,
                request_id,
                error,
                ..
            } => {
                if let Some(reply) = self.waiting.remove(&request_id) {
                    let name = self.config.name_of(&peer).unwrap_or("the peer");
                    let _ = reply.send(Err(format!("{name}: {error}")));
                }
            }
            _ => {}
        }
    }

    /// A peer asked for a pane's stream: checked as reading the pane
    /// (`output`, `events`) or typing into it (`input`, an operator's,
    /// at its typing rate), then piped to the session's.
    fn stream_asked(&mut self, peer: PeerId, request: &Request, mut stream: libp2p::Stream) {
        let params: Value = serde_json::from_str(&request.params).unwrap_or(Value::Null);
        let pane = params.get("pane").and_then(Value::as_u64);
        let mut entry = json!({
            "at_ms": now_ms(),
            "peer": self.guard.name(&peer).unwrap_or("?"),
            "id": peer.to_string(),
            "method": format!("stream {}", request.method),
            "pane": pane,
        });
        let kind = request.method.clone();
        let checked = match kind.as_str() {
            "output" | "events" => Ok("pane.read"),
            "input" => Ok("pane.type"),
            other => Err(format!("{other}: not a stream (output, events, input)")),
        }
        .and_then(|method| {
            let checked = Request {
                method: method.to_owned(),
                ..request.clone()
            };
            self.guard.check(&peer, &checked, &params, now_ms())
        })
        .and_then(|lets| {
            if kind == "input" && lets.role < Role::Operator {
                Err("input needs the operator role".to_owned())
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
        });
        match checked {
            Err(why) => {
                entry["status"] = format!("refused: {why}").into();
                self.audited(entry);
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
            Ok((lets, imux)) => {
                entry["status"] = "ok".into();
                entry["role"] = lets.role.name().into();
                self.audited(entry);
                if lets.typed {
                    let _ = self.local.try_send(Local::Typed {
                        peer: lets.peer,
                        pane: pane.map_or(Value::Null, Value::from),
                    });
                }
                let typing = self
                    .config
                    .peers
                    .values()
                    .find(|known| known.id == peer)
                    .map_or(crate::config::TYPING, |known| known.typing);
                let session = self.here.session.clone();
                tokio::spawn(async move {
                    if let Err(err) = pipe(&imux, &session, pane, &kind, typing, stream).await {
                        eprintln!("imux-mesh: a peer's {kind} stream: {err}");
                    }
                });
            }
        }
    }

    /// A peer's request: checked, then made of the session.
    fn request(&mut self, peer: PeerId, request: &Request, channel: ResponseChannel<Response>) {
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
                self.audited(entry);
                let _ = self.swarm.behaviour_mut().calls.send_response(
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

/// Pipes pane `pane`'s stream `kind` of session `session` and a peer's
/// `stream`, through `imux stream`: output and events to the peer; input
/// from it, at `typing` bytes a second at most.
async fn pipe(
    imux: &Path,
    session: &str,
    pane: Option<u64>,
    kind: &str,
    typing: f64,
    mut stream: libp2p::Stream,
) -> Result<(), String> {
    use futures::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut command = tokio::process::Command::new(imux);
    command.args(["stream", "-t", session]);
    if let Some(pane) = pane {
        command.args(["-p", &pane.to_string()]);
    }
    let input = kind == "input";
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
        // An allowance of bytes, refilled at `typing` a second, to sixteen
        // seconds' worth.
        let (most, mut allowance, mut at) = (typing * 16.0, typing * 16.0, Instant::now());
        loop {
            let read = stream
                .read(&mut buffer)
                .await
                .map_err(|err| err.to_string())?;
            if read == 0 {
                break;
            }
            #[expect(clippy::cast_precision_loss, reason = "a length")]
            let bytes = read as f64;
            allowance = (allowance + at.elapsed().as_secs_f64() * typing).min(most);
            at = Instant::now();
            if allowance < bytes {
                tokio::time::sleep(Duration::from_secs_f64((bytes - allowance) / typing)).await;
                allowance = bytes;
                at = Instant::now();
            }
            allowance -= bytes;
            to.write_all(&buffer[..read])
                .await
                .map_err(|err| err.to_string())?;
        }
        drop(to);
        let _ = child.wait().await;
    } else {
        let mut from = child.stdout.take().ok_or("no way out of the stream")?;
        loop {
            let read = from
                .read(&mut buffer)
                .await
                .map_err(|err| err.to_string())?;
            if read == 0 {
                break;
            }
            // The peer gone: the pane's stream is let go.
            stream
                .write_all(&buffer[..read])
                .await
                .map_err(|err| err.to_string())?;
        }
        let _ = stream.close().await;
    }
    Ok(())
}

/// The audit log's usual place: `audit.log` in the mesh's state folder.
#[must_use]
pub fn audit_path() -> Option<PathBuf> {
    crate::config::state_dir().map(|dir| dir.join("audit.log"))
}
