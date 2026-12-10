# The mesh: design and threat model

Status: the build order below is built (`crates/imux-mesh`), steps 1
to 5; what is left is in Later. The mesh (`imux mesh`, use cases U3, U6,
U9) connects imux sessions on many machines over libp2p, so a client on
one machine can list, read, type into, open and close panes on hundreds
of others, and an orchestrator (`imux dag`, an agent) can run work across
them. The fleet (`imux fleet`) reaches machines over SSH, Kubernetes, Docker
or the mesh; the mesh is for what SSH does badly: hundreds of nodes at once, nodes behind NAT,
events from every node to every other, no SSH daemon to keep open.

A mesh node can type into every terminal on its machine: it is remote
code execution by design. The threat model comes first, and every
default is the safe one.

## What it is

- **A node** is `imux mesh` running as an extension of one session on
  one machine (`role = "admin"`: it calls every host method for its
  peers). It has a libp2p identity: an Ed25519 key in
  `$XDG_STATE_HOME/imux/mesh/key` (mode 0600), its peer ID derived from
  it.
- **Transports**: QUIC (UDP), and TCP with Noise and Yamux where UDP is
  blocked. Both encrypt and authenticate the peer's key.
- **Finding peers**: static addresses in the config first; then a
  bootstrap list and Kademlia; mDNS on a LAN only when switched on; relay
  and DCUtR (hole punching) for nodes behind NAT, through relays the
  owner names.
- **Messages**: requests (a peer calling one of the node's methods) and
  their answers as libp2p request-response streams, Protobuf-encoded
  (decided: protobuf on the mesh, JSON lines locally); events over
  gossipsub topics; pane streams (`output`, `events`, `input`, `gate`) as
  libp2p streams of their own, each kind its own protocol
  (`/imux/mesh/stream/output/1`, …), carrying bytes as they are; and
  channels, each a stream of its own (`/imux/mesh/channel/1`). Over QUIC
  each is a QUIC stream in the one connection between two nodes, flow
  controlled apart: a stalled reader of one holds up no other.
- **Addressing**: `node/session/pane`, so the local contracts carry over
  (the service protocol already leaves room for it).

## Assets

1. The terminals: what runs in them, and the right to type into them
   (shells, often with credentials loaded: cloud tokens, kubeconfigs).
2. What they show: output with secrets in it.
3. The node keys: whoever holds one is that node.
4. The mesh itself: its membership, its availability.
5. The audit trail: who did what, where.

## Adversaries

| Who | Can | Wants |
|---|---|---|
| A stranger on the internet | reach a node's port, speak libp2p | to run commands; to map the fleet |
| A network attacker (on path) | read, drop, replay, alter traffic | to read output, inject keystrokes |
| A peer that is allowed, compromised | everything its role allows | to spread: from one node to all |
| A viewer (a person allowed to watch) | read-only calls | to type, to escalate |
| A stolen node key | be that node | its access, quietly |
| A noisy or broken peer | flood requests and events | to take the mesh down |
| A malicious relay or bootstrap node | see who talks to whom, drop traffic | to map, to partition |

Out of scope: a root user on a node's own machine (it owns the
terminals anyway); a compromised imux binary or build chain (covered
by release signing, separately).

## Threats and what answers each

**T1. A stranger runs commands.** Answer: *deny by default*. A node
accepts no peer that is not on its allow list (`[peer.NAME] id =
"12D3Koo…"`), checked at connection after Noise or QUIC has proved the
peer holds the key; everyone else's connection is closed before any
request is read. The mesh is off unless configured, and listens on
nothing until it is. An optional private-network key (libp2p `pnet`, a
shared secret) keeps strangers from even finishing a handshake, for
fleets that want it.

**T2. Traffic read or altered on the way.** Answer: QUIC (TLS 1.3) and
Noise XX encrypt and authenticate every connection, bound to the peer
IDs; there is no plaintext mode. Replays within a connection are stopped
by the transport; requests carry a fresh ID and a timestamp, and a node
refuses one older than 30 s or seen before.

**T3. An allowed peer goes bad and spreads.** Answer: least privilege
per peer, and no transitive trust.
- Each peer gets a role on each node: `viewer` (list, read, stream
  output), `operator` (type, open, close, run), `admin` (every host method).
  Default: `viewer`. A node's own `mesh.*` methods (reload, revoke,
  peers) are never called from a peer: they are the node's person's.
- Operator rights can be narrowed: to sessions (`sessions = ["build"]`),
  to commands a pane may be opened with (`open = ["kubectl get *",
  "make test"]`: the words as written, more arguments only after a
  last `*`),
  never to "everything" by accident.
- A node never acts for a third node: a request names its caller, and
  the caller must be the peer on the connection. No forwarding, no
  "on behalf of", so one compromised node gives only its own rights on
  each node that allows it.
- Per-peer rate limits on requests and on bytes typed.

**T4. A viewer escalates.** Answer: the role is checked by the node that
owns the panes, on every request, against the method's role in the host
API table (the same check the kernel does locally today). Streams are
opened read-only for viewers; an `input` stream needs an operator.

**T5. A stolen node key.** Answer: keys can be revoked and rotated:
removing a peer ID from allow lists ends its access at the next
connection (and current connections are closed when the config
reloads). A signed revocation can be gossiped (below), so a fleet hears
of it at once. People's keys can be held in a YubiKey ([PKI](pki.md)); later
(backlog): the node's own key too, so it cannot be copied off it.

**T6. Flooding.** Answer: limits everywhere. Connection limits per peer
and in total; request rate and size limits per peer; gossipsub peer
scoring and message validation (a message from a peer not allowed, or not
signed by its author, is dropped and scores against the peer that sent
it); stream back-pressure (a slow reader slows the pane's stream, never
the pane: today's behaviour, which drops a reader too far behind).

**T7. Relays and bootstrap nodes map or partition the mesh.** Answer:
relays and bootstrap nodes are named by the owner, never discovered;
they carry encrypted traffic only. A node reachable directly does not
use a relay. Kademlia records hold peer IDs and addresses only, never
what a node runs.

**T8. Events forged or misused.** Fleet-wide events (a user's message to
every node, U6) are gossipsub messages signed by their author's key;
each node checks the author is allowed to publish that topic before it
reacts. A node reacts only to topics its config subscribes to, with
handlers it configured (no event runs an arbitrary command by itself).

**T9. Nobody can tell what happened.** Answer: every request a node
answers is written to its audit log (who, what method, what pane, the
answer's status; never the text typed or the output read), and the
store keeps it when `imux store` runs. Typing into a pane from the mesh
shows on the bar's `mesh` segment (who types where), so a person
watching sees it.

**T10. Secrets in output travel.** Answer: this is the purpose (reading
output remotely), so it is bounded: viewers see only what roles allow,
streams are encrypted in transit, nothing is stored on the way (relays
see ciphertext), and archive or search on a node stay that node's own.

## Defaults

| Setting | Default |
|---|---|
| Mesh | off; listens on nothing until configured |
| Bootstrap nodes' and relays' rights | none (`role = "none"`) |
| Peers | none allowed; each named by its peer ID |
| A peer's role | viewer |
| mDNS | off |
| Relays, bootstrap | none; named by the owner |
| pnet key | off (on when set) |
| Request age | 30 s at most |
| Audit log | on |

## Configuration (sketch)

```toml
# ~/.config/imux/mesh.toml
listen = ["/ip4/0.0.0.0/udp/4001/quic-v1", "/ip4/0.0.0.0/tcp/4001"]
bootstrap = ["/dns4/hub.example.com/udp/4001/quic-v1/p2p/12D3KooW…"]
relays = ["/dns4/relay.example.com/tcp/4001/p2p/12D3KooW…"]
mdns = false
# pnet = "~/.config/imux/mesh/swarm.key"

[peer.laptop]
id = "12D3KooWLaptop…"
role = "operator"
addr = ["/ip4/10.0.0.2/udp/4001/quic-v1"]   # where to call it (step 1: static)
rate = 20.0                                  # its requests that act, a second; burst = 40
# reads = 100.0                              # its calls as a viewer, a second: 5 × rate,
#                                            # reads_burst 5 × burst, unless said

[peer.ci]
id = "12D3KooWCi…"
role = "operator"
sessions = ["build"]
open = ["make *", "cargo build *"]

[peer.dash]
id = "12D3KooWDash…"           # watches only
```

## What it adds to the contracts

One thing in the core: a service's call may name a role, at most its own
(`{"call": {…, "role": "viewer"}}`), and the kernel makes the call with
the lower of the two. The mesh (an admin) calls the session's methods
with each peer's role that way, so the session's own check (T4) is the
one that refuses a viewer's typing, for host methods and extensions'
alike. Otherwise `imux mesh` is an extension. It provides
`mesh.*` (`mesh.peers`, `mesh.call` with a `node`, `mesh.publish`,
`mesh.say`, `mesh.revoke`, `mesh.revocations`, `mesh.reload`, and `mesh.join` and `mesh.leave` ([joining a network](#joining-a-network-and-leaving-it)); a pane's
stream is `imux mesh stream`), and the fleet's selectors reach mesh nodes as they reach
SSH ones (a node written `mesh = "PEER"`), so `imux dag` tasks and agents run on
them unchanged. The reserved `fleet.*` namespace stays the fleet's.

## Build order

1. Identity, allow list, roles, audit log, and request-response over
   QUIC between two static peers; `mesh.call` for read-only methods.
   Tested with a hostile peer: not allowed, a viewer typing, replayed and
   stale requests, a flood. **Built**: with per-peer rate limits from
   step 2 (the flood test needs them), and roles honoured as configured
   (an operator peer may type; narrowing it is step 2). A peer has two
   allowances: a call made as a viewer (a viewer's every call, and an
   operator's looks: imux's own `pane.streams`, the tree's `pane.list`,
   an `output` or `events` stream) changes nothing, so it counts among
   its `reads` (5 × `rate` and `burst` unless said); one that acts
   (typing, opening, closing) among its `rate`, so looking never spends
   what a peer acts with. Requests travel
   as Protobuf (`wire.rs`), framed by length, at most 1 MiB (answers
   32 MiB).
2. Operator methods, narrowing (`sessions`, `open`), rate limits; pane
   streams. **Built**: `sessions` makes a peer a viewer
   outside the sessions named; `open` lets it open panes with the
   command lines named (their words as written, more only after a last
   `*`; no `env`, terminals only), type
   into, close and focus only the panes it opened (forgotten when they
   close), and call anything else as a viewer. Typing has a rate of its
   own (`typing`, bytes a second), and the bar shows who types where
   (T9). Streams (`imux mesh stream NODE [-p PANE] output|events|input|gate`)
   travel on `/imux/mesh/stream/KIND/1`, one protocol a kind
   (`/imux/mesh/stream/0`, the older one shared by all, still taken): a header (a request, checked by the
   guard as reading the pane, or as typing into it for `input`), then
   bytes as they are, piped to the pane's own stream on the node that
   owns it; `input` is held to the peer's typing rate. The command
   (`stream`, `run`, `channel`) reaches the mesh through its session's
   node, at its door: a socket beside the session's (`NAME.mesh`, in the
   sockets' folder only its owner can open), where the node does what it
   is asked (a call, a stream opened) over the connections it holds and
   joins the stream's bytes to the command's. So a command makes no
   handshake of its own, and a peer sees one connection from a machine
   however many commands run there. The session the command runs in is
   used, or the one `-t` names, else any of the machine's; only when no
   session's node of the machine's key answers (or `--key` or `--config`
   names another) is the command a node of its own for the while,
   listening on nothing, which closes its connections as it ends.
3. Kademlia, bootstrap, relays and DCUtR; then mDNS; pnet. **Built**:
   a private Kademlia (`/imux/mesh/kad/1.0.0`, addresses learnt by
   identify) finds a peer named by ID alone through the `bootstrap`
   nodes; `relays` are reserved and listened through (`p2p-circuit`),
   DCUtR making connections direct; `relay = true` serves allowed peers,
   with circuits of an hour and 1 GiB (libp2p's defaults are for hole
   punching only); `mdns = true` takes only allowed peers' addresses;
   `pnet` puts TCP behind the shared key and refuses a QUIC listener,
   which cannot carry it. Bootstrap nodes and relays connect through the
   allow list like anyone, and `role = "none"` gives them no calls.
4. Gossipsub events and signed fleet-wide messages (U6), revocations.
   **Built**: gossipsub with strict signing and validation by the node:
   a message is taken (and passed on) only when its author, proved by
   its signature, is a peer allowed to `publish` its topic here, and the
   node `subscribe`s to it; else it is rejected, scoring against the
   peer that sent it, and audited. Taken events are published in the
   session as `mesh.event.TOPIC` with who sent them; `message` shows in
   the bar (`mesh.say`). `share` sends a session's events out.
   `mesh.revoke` revokes a peer here (closed at once, kept across
   restarts, in imux store's database or else the state folder's
   `revoked`, over whatever the configuration says) and gossips `revoke`,
   which every node that lets the revoker publish it applies too.
   `mesh.reload` takes the configuration again: peers gone are
   disconnected (T5).
5. A tree view of hundreds of nodes; the fleet's `mesh = "PEER"` nodes.
   **Built**: `:mesh` draws the peers as a tree in a feed pane, grouped by
   their first tag, a node's panes asked of it only when it is opened,
   a pane opened watched here (`imux mesh stream`). And a node with `mesh = "PEER"` is reached by
   `imux mesh run PEER -- CMD`: one stream, `/imux/mesh/run/1`, its
   header the command (`{"command", "cwd"?, "size"?, "tty"?}`), checked
   by the guard as the `pane.open` it makes. The node there does every
   step with its own session: opens a gated, held pane, reads its
   `output` and `events`, opens its `gate` once both are read, and sends
   back frames (a tag byte, a length, the bytes) of its output and at
   last its exit code; the command prints the output and exits with the
   code (`--tty`: stdin sent as frames typed into the pane, at the
   peer's typing rate, the terminal raw). The pane is closed at its exit,
   or at once when the command goes. A node too old to take the
   protocol is run a step at a time, as before: `pane.open`, `output`
   and `events` streams, `pane.streams` until both are read, `gate`.

## Where its records are kept

While `imux store` runs, in its database (`store.mesh.*`): the
configuration (`mesh_config`: mesh.toml's own fields as JSON, taken from
the file the first time the store has none, then changed with
`imux mesh peer add|rm`, `imux mesh config import` or `mesh.configure`,
each checked as the file is and taken at once); the revocations
(`mesh_trust`: the peers revoked here and the CA's lists taken, only
ever added to, joined with what the files hold); the audit trail (the
`mesh.audit` events); each peer's last state (`mesh_peer`: connected,
where, admitted until when); and each session's door (`mesh_door`,
which shell commands try first, a path outside the sockets' folder
never taken). Reading what grants access needs an operator, changing it
an admin. Without a store, mesh.toml, the state folder's `revoked` and
`revocations`, `audit.log` and the sockets' folder are used as before;
a store that comes up later (`store.ready`) takes them over, and one
that stops answering hands them back. Keys are never kept there.

## Joining a network, and leaving it

A node joins a network in one step: `imux mesh join` (or `mesh.join`,
or an agent's `mesh_join`) adds the network's addresses (`--bootstrap`,
`--relay`), its private key (`--pnet-key FILE`), its CA (`--ca-root`,
`--ca-most`) with this node's chain (`--chain FILE`), and with
`mesh.join`'s `peers`, peers named outright. The secrets are read from
files, never typed where `ps` shows them, and kept in files of their own
in the state folder (`network.pnet`, `network.chain`, mode 0600). The
configuration, in the store or in mesh.toml, names those files. No
answer repeats a secret. With no `--listen` and none before, the node
listens on port 4001: TCP with a private key (QUIC cannot carry one),
QUIC without.

`imux mesh leave` takes the network out again: its addresses, key and
CA, and with `--forget-peers` its peers. It deletes the secrets' files.
Both restart the node, since where it listens, its key and its CA are
taken only at a start. The node's own key and where it listens stay.
Both need an admin, as `mesh.configure` does.

```sh
imux mesh pnet-key > ~/net.key          # once, for the whole network
imux mesh join --bootstrap /ip4/10.0.0.1/tcp/4001/p2p/12D3KooW... --pnet-key ~/net.key
imux mesh leave
```

<div class="cast" data-src="casts/join.cast"></div>

## Channels

A channel is an imux topic (`imux pub crew.done …`, `imux sub 'crew.*'`)
carried between two sessions on a QUIC stream of its own. A node keeps
one open to each peer that names `channels`, bridged both ways to its
session, and opens it again whenever it ends:

```toml
[peer.hub]
id = "12D3KooW…"
addr = ["/ip4/10.0.0.1/udp/4001/quic-v1"]
channels = ["crew.*"]   # kept open to hub: crew.* here is crew.* there
publish = ["crew.*"]    # what hub may publish here (patterns, as topics)
```

The stream's header names the topics; then JSON lines go both ways
(`{"topic": …, "data": …}`). The node that serves it checks the peer as
it checks a call (its role, the request fresh and not replayed, its
rate), sends what its session publishes under those topics, and
publishes what the peer sends only where that peer's `publish` allows:
the rest is dropped, the channel kept. Locally each end is `imux
channel TOPICS`, a session connection both ways that is never sent its
own messages, so a bridge does not echo. Bridges must form a tree (a
star around a hub, as `make cluster` makes): a cycle of them would pass
a message round.

`imux mesh channel NODE TOPICS…` puts stdin and stdout on a channel of a
peer, for a script.

### A cluster in containers

`make cluster` (`examples/cluster/cluster.sh`, `NODES=3`) starts
containers, each an imux session with a mesh node (this build's
binaries, mounted), joined over QUIC to session `cluster` on this
machine, each keeping a channel of `crew.*` open to it. Its keys and
configuration are its own (`target/cluster`). `make cluster-test` checks
it: each node's `crew.hello` heard here, the host's `crew.back` heard in
each node, a command run in each node over the mesh. `make
cluster-down` stops it. The crew runs across it too
([MCP](mcp.md#across-a-cluster)).

Each step is reviewed against this document before it merges; a change
to a default is a change to this document first.

## Later

- The node's own key held in a YubiKey, as people's are ([PKI](pki.md)),
  so it cannot be copied off its machine (T5).
- A remote pane's size following the pane watching it (`run --tty`).
- The tree showing fleet-wide events (the store keeps them:
  `store.events {"topic":"mesh.event"}`).
