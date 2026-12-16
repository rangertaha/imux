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
  peers), and the store's record of its grants (`store.mesh.*`), are
  never called from a peer: they are the node's person's.
- What the person keeps of their own (what they typed, passwords at a
  prompt too: `input.history`, `input.read`, `input.replay`,
  `store.typed`; their notes: `note.list`, `note.read`, `store.notes`;
  `operator.read`; and the store's events of their topics, `operator.`,
  `input.` and `note.`, or of every topic, `store.events` naming none) is
  read from a peer by an admin alone: a peer let in to watch, or to run
  things, never reads it. Locally these stay a viewer's (the person's
  own agents).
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
reacts. Each carries the time it was made, signed with it: one older
than 30 s is refused, and gossip remembers what it has seen for twice
that, so a message kept and sent again later (by any peer passing
gossip on) is never taken twice. The CA's revocation lists are the
exception: they carry their own time, and an older one is never taken
over a newer. A node reacts only to topics its config subscribes to, with
handlers it configured (no event runs an arbitrary command by itself).

**T9. Nobody can tell what happened.** Answer: every request a node
answers is written to its audit log (who, what method, what pane, the
answer's status; never the text typed or the output read), always, and
the store keeps a copy when `imux store` runs. Past 16 MiB, `audit.log`
is moved to `audit.log.1` (the one before taken away) and begun again; a
stranger (a key no peer entry nor certificate lets in) refused for
presenting no certificate is a line a minute, its refused calls and
streams another line a minute, and at most 30 such lines a minute,
each saying how many refusals before it were not written. Typing into a pane from the mesh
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
`mesh.say`, `mesh.revoke`, `mesh.revocations`, `mesh.reload`,
`mesh.config`, `mesh.configure`, `mesh.peer`, and `mesh.join` and `mesh.leave` ([joining a network](#joining-a-network-and-leaving-it)); a pane's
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
   owns it; `input` is held to the peer's typing rate. Each stream is
   an `imux stream` on the node that owns the pane while it is open, so
   a peer has at most 32 open there at once; past that one is refused
   (`busy: 32 streams open here already`). The command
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
   restarts, in the state folder's `revoked` and in imux store's
   database too, over whatever the configuration says: as a peer, a
   bootstrap node or a relay; out of the routing table, never handed to
   a lookup) and gossips `revoke`,
   which every node that lets the revoker publish it applies too.
   `mesh.publish` never tells `revoke` nor `revocations`: the node's
   own, told by `mesh.revoke` and `mesh.revocations` (an admin's).
   `mesh.reload` takes the configuration again: peers gone are
   disconnected (T5).
5. A tree view of hundreds of nodes; the fleet's `mesh = "PEER"` nodes.
   **Built**: `:mesh` draws the peers as a tree in a feed pane, grouped by
   their first tag, a node's panes asked of it only when it is opened,
   a pane opened watched here (`imux mesh stream`). And a node with `mesh = "PEER"` is reached by
   `imux mesh run PEER -- CMD`: one stream, `/imux/mesh/run/1`, its
   header the command (`{"command", "cwd"?, "size"?, "tty"?, "start"?}`),
   checked by the guard as the `pane.open` it makes; a peer has at most
   16 runs going there at once (past that: `busy: 16 runs open here
   already`). The node there does
   every step with its own session: opens a gated, held pane, reads its
   `output` (all of it: `output:wait`, the program held back while the
   command here reads slowly, as a pipe holds back its writer, never a
   byte lost) and `events`, answers, and opens its `gate` once the
   command says go (`"start": "go"`, a frame of its own after the
   answer): a run opened again for want of an answer, or a command gone
   before it had one (Ctrl+C), never starts its program, so none runs
   twice. It sends back frames (a tag byte, a length, the bytes) of its
   output, an empty one as it starts and every 5 seconds while there is
   no output, and at last its exit code (a program killed: 128 and the
   signal, as a shell says it); the command prints the output and exits
   with the code. A node that has sent the empty frame and then says
   nothing for 15 seconds (stopped, or its link lost with nothing to say
   so, as TCP and relays can) is taken for gone: the command fails, `no
   word from the node in 15 s`. `--tty` (`-T`; `-t` names the session,
   before or after `run` alike: `imux mesh run -t build web1 -- make`):
   stdin sent as frames typed into
   the pane, at the peer's typing rate, the terminal raw; its size sent
   only when known, within what a pane takes, and sent again each time
   it changes (a window resized, a split moved), the pane there sized to
   it (`pane.resize`) while no client there draws it: one that does
   gives it the size of its place in the layout. Without `--tty` the pane
   still is a terminal, but its output comes out as the program wrote
   it: nothing is echoed there, and the terminal's `\n` → `\r\n` is
   undone here; what the terminal answers a program's queries (`ESC [
   c`) still reaches the program's stdin, and a program that changes the
   terminal's settings itself (`stty -onlcr`, a full-screen program) is
   better run with `--tty`. A `--cwd` that is not a folder there is
   refused (`no such folder: …`), as `pane.open`'s and `imux open
   --cwd`'s are, never run in the home folder instead. The pane is
   closed at its exit, or as soon as the command goes: its side closed,
   or any frame to it failing (the empty ones find it gone however
   quiet the program is). A command whose machine vanishes without a
   word (powered off, its link cut) is not seen to go at once: the
   frames to it fail once the connection is given up for silent, so the
   program there ends within about 40 seconds. It is the node's own (`pane.open`'s `owned`):
   if the node ends first (killed, or stopped), its session closes it,
   so no program run for a peer outlives the run. Interrupted (Ctrl+C, a
   hangup, a kill but `-9`), the command closes its side and exits with
   128 and the signal. A node too old to take the protocol is run a
   step at a time, as before: `pane.open`, `output` and `events` streams,
   `pane.streams` until both are read, `gate`; the command closes that
   held pane itself, interrupted too, even one whose `pane.open` was
   still under way.

## Where its records are kept

While `imux store` runs, in its database (`store.mesh.*`): the
configuration (`mesh_config`: mesh.toml's own fields as JSON, taken from
the file the first time the store has none, then changed with
`imux mesh peer add|rm` (`mesh.peer`: made by the node, on the
configuration as it is then, so two at once each count), `imux mesh
config import` or `mesh.configure`, each checked as the file is and
taken at once); the revocations
(`mesh_trust`: the peers revoked here and the CA's lists taken, only
ever added to, joined with what the files hold); the audit trail (the
`mesh.audit` events); each peer's last state (`mesh_peer`: connected,
where, admitted until when); and each session's door (`mesh_door`,
which shell commands try first, a path outside the sockets' folder
never taken). Reading what grants access needs an operator, changing it
an admin. The files are kept all the same, never older than the store:
the configuration the store holds is copied into the state folder
(`config.json`, taken in place of mesh.toml while mesh.toml says what
it said when copied; a mesh.toml changed since is the person's word), the
revocations to the state folder's `revoked` and `revocations` (joined
to what they hold, under a lock, so two sessions writing at once each
add), and every audit entry to `audit.log`. A node that finds no store
(it stopped, is not up yet, or is another session's, waiting on the
database) takes the files, and lets no peer back in that the store took
away or revoked. A store that comes up later (`store.ready`, each time
it comes, a store killed with `-9` too) takes them over: when mesh.toml
was changed while no store answered (a peer taken away, a role lowered)
and the store's configuration is still the one copied, mesh.toml's is
kept in the store in place of it, never lost to the older one; when
both changed, neither is taken (either could let back in a peer the
other took away): the node keeps what it runs, or stays off, and says
so, until `imux mesh config import FILE` keeps the one to keep. A
change made straight to the store (`store.mesh.configure`,
`store.mesh.trusted`, by an admin) is told (`store.mesh.changed`), and
the node takes it at once, its copy refreshed. A node takes another
session's revocations too: it reads the state folder's again when they
change (looked at every second) and at each reload. A shell command's
own node (`imux mesh run` with no session's node to use) holds the same
revocations, the files' and the store's, and refuses to start when
they cannot be read. Each session's peers' states are forgotten as its
store starts and as it ends.

On a machine with a YubiKey, the node's key is kept there too, sealed to
the YubiKey (`mesh_key`). The node seals it before it goes, so the
database never holds it open, and nothing on the disk opens it: a copy
of the database, a backup or the whole disk is not enough. The key is
sealed to a P-256 key in one of the YubiKey's PIV slots (9d, made to want
a touch), through a throwaway key's ECDH with it and XChaCha20-Poly1305;
sealing needs only its public key, and opening needs the YubiKey to
agree the secret: its PIN and a touch. The node opens its key as it
starts.

The state folder keeps the sealed key's copy (`key.sealed`), which the
node starts from, and which the store gives back when it is lost, and
`unlock`, which names the YubiKey's slot (no secret). A machine with no
YubiKey set up keeps its key as it always did, open in the state folder
(`key`, mode 0600), and never in the store. `--key FILE` names a key that
is used as it is and never sealed.

```sh
ykman piv keys generate --touch-policy ALWAYS 9d pub.pem   # once, on the YubiKey
imux mesh key seal --pkcs11 /usr/lib/x86_64-linux-gnu/libykcs11.so 9d   # sealed to it: PIN, a touch
imux mesh unlock                 # the session's node, locked at its start: PIN, a touch
imux mesh key list               # the store's keys, the YubiKey, what the state folder holds
imux mesh key export ~/web1.key  # the node's key, open, to a new file (0600)
imux mesh key import ~/web1.key  # made this node's; its peer ID changes
imux mesh key rotate             # a new key, its peers following it
imux mesh key rotate --status    # who has taken it so far
```

### Rotating a node's key

`imux mesh key import` changes a node's peer ID, and every peer that
knew the old one has to be told by hand. `imux mesh key rotate` changes
it without that:

1. It makes a new key and a *handover*: both keys' public halves, the
   time, and each key's signature over both IDs.
2. The session's node, still running on the old key, gives the handover
   to every peer in its configuration, and again to each one as it
   connects (`mesh.handover`).
3. The new key is put in place, sealed to the YubiKey when one is set up,
   as `key import` would. The node goes on with the old key until it
   restarts.

A peer takes a handover only from the old key itself, and only while it
knows a peer by that key. It keeps the handover with its revocations (the
trust record, in the store and the state folder) and from then on knows
that peer by the new key, under the same name, with the same role,
sessions, tags and limits. A handover never gives a peer more than it
had. The old key is let in beside the new one (named `NAME@` and the end
of its ID in `mesh.peers`) until the new one first connects, for a week
at most.

Restart the node once its peers have the handover (`imux mesh stop;
imux mesh start`). A peer that never took it doesn't know the new key and
has to be invited again. A second `key rotate` is refused while a
handover is under way.

Revoking the old key revokes the key it handed over to as well: a stolen
key can't hand itself over to a new key out of reach. Peers admitted by
certificate (`[ca]`) aren't handed over; they enroll again with the new
key.

`imux mesh key seal` seals the key and opens it again (the touch)
before it removes the open file, so a key that would not open is never
the only one left. `libykcs11` wants a certificate in the slot to show
its key, so give it one (`ykman piv certificates generate`, or any
certificate holding its public key).

PKCS#11 shows a private key only once logged in, so opening a sealed
key takes the YubiKey's PIV PIN as well as the touch: shell commands
ask for it on the terminal (not shown), or take `IMUX_PKCS11_PIN`. The
session's node has no terminal: with no `IMUX_PKCS11_PIN` in its
session's environment it starts locked (`mesh.peers` says so), and
`imux mesh unlock`, in any terminal, asks for the PIN and gives it to
it (`mesh.unlock`, an admin's); it opens its key (the touch) and
starts.

Asked to end (SIGTERM, as its session stops it), the node takes its
door away, keeps what it was told to (revocations, audit entries),
closes its peers' connections and exits, within the 2 seconds a
session gives it.

## Joining a network, and leaving it

A node joins a network in one step: `imux mesh join` (or `mesh.join`,
or an agent's `mesh_join`) adds the network's addresses (`--bootstrap`,
`--relay`), its private key (`--pnet-key FILE`), its CA (`--ca-root`,
`--ca-most`) with this node's chain (`--chain FILE`), and with
`mesh.join`'s `peers`, peers named outright. The secrets are read from
files, never typed where `ps` shows them, and kept in files of their own
in the state folder (`network-N.pnet`, `network-N.chain`, mode 0600). The
configuration, in the store or in mesh.toml, names those files. No
answer repeats a secret. With no `--listen` and none before, the node
listens on port 4001: TCP with a private key (QUIC cannot carry one),
QUIC without.

`imux mesh leave` takes the network out again: its addresses, key and
CA, and with `--forget-peers` its peers. It deletes the secrets' files
its configuration names, never another session's; a join that fails
deletes those it wrote.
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
rate), sends what its session publishes under those topics (the session's own,
`input.*`, `pane.*`, `note.*`, `mesh.*` and the rest of what only it
publishes, to an admin's channel alone: a `*` from anyone else is
refused), and
publishes what the peer sends only where that peer's `publish` allows:
the rest is dropped, the channel kept. A peer has at most 16 channels
(lists of topics) on a node at once: the one it has open, and each it
closed for the minute its session side waits for it to come back (a
channel closed within a second of opening, never in use, is let go at
once); past that a new one is refused (`busy: 16 channels open here
already`), one it has opened again never. Locally each end is `imux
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

## Files

`imux cp` (the same as `imux mesh cp`) copies files and folders between
this machine and a node, as `scp` does, one side `NODE:PATH`:

```sh
imux cp db1:~/logs/app.log .          # pulled here
imux cp ./build db1:/srv/app/         # pushed into a folder there
imux cp --force ./build db1:/srv/app/ # a file there with other content replaced
imux cp --from db2 --from db3 db1:/srv/app/build ./build   # chunks from all three
```

A node takes part only for the folders it shares, and only for the role
it names (an admin's unless said):

```toml
[files]
folders = ["~/shared", "/srv/app"]  # nothing is shared until listed
role = "admin"                      # or "operator"
most = "10G"                        # the most one transfer brings here
```

It goes on a stream of its own, `/imux/mesh/file/1`, checked as a call
is (`file.get`, `file.put`: the peer's role, the request fresh and not
replayed, its rate), then against `[files]`: the path, links resolved,
must be inside a shared folder; every transfer is in the audit log, at
most 4 at once from a peer.

Files are content addressed. Each is cut where its content says
(FastCDC, chunks of 16 to 256 KB, 64 KB on average) and each chunk is
named by its BLAKE3 hash. The side that sends lists the tree, each
file's chunks with it; the side that receives asks only for the chunks
it has nowhere else (the file it replaces, a copy cut short before) and
checks each one's hash as it lands. So a copy made again sends nothing,
a file changed in the middle sends only the chunks near the change, and
a copy cut short goes on where it stopped. Whichever side opened the
stream, the one that receives drives it.

With a store, each side keeps where the chunks of the files it sent or
took are (files of 1 MB or more; `store.chunks.find`, `store.chunks.keep`,
an admin's): a copy then takes a chunk from any of them, not only the
file it replaces, so the same build copied to a second folder sends
nothing. A place is taken only while its file is as it was kept (its
size, modified time and inode the same), and each chunk's hash is
checked again as it is read. The index keeps at most 4 million places,
the oldest let go; with no store, a copy reuses only the file it
replaces.

A pull can take chunks from other nodes too (`--from NODE`, as many as
wanted). For each file of 1 MB or more, the chunks not here already are
shared out, the node that sends one share and each other node one, all
at once; what the others lack, the node that sends gives after. Another
node answers (`file.chunks`, checked as `get` is) only from its index:
files it has sent or taken, inside a folder it shares, as they were
kept. Each chunk is checked by its hash as it lands, whoever gave it,
and a node that fails is asked no more. The file's wants go in rounds,
so a chunk can be asked again of the node that sends; chunks are
written where they go in the file, so they can come in any order.

A copy shows how far it is on stderr (a percent, bytes done of the
tree's, the rate); run in an imux pane, it also sets the pane's
progress (OSC 9;4), so the pane's bar and the progress list follow it,
red if it fails. The sender says the tree's size first, so both ends
know the whole. A node lists the transfers peers have going on it, each
with its peer, `get` or `put`, the path, and bytes done of the total:
`imux call mesh.transfers` (an operator's).

On the command line, `:cp FROM TO` runs `imux cp` in a pane of its own,
in the folder of the pane it was typed in; the pane stays when it ends,
to read. An agent copies with `mesh_copy` and lists with
`mesh_transfers` ([MCP](mcp.md)).

What lands, lands safely:

- A name in the tree is plain parts only (no `..`, nothing absolute),
  and nothing is written through a link, one there already or one the
  tree made.
- Each file is written as `.NAME.imux-part` beside its place and moved
  over it once whole: never half a file.
- A file there with other content is refused unless `--force`; one with
  the same content is left as it is.
- Links are kept as links, never followed; of a file's mode only the
  executable bit is kept.

## Port forwarding

`imux forward` (the same as `imux mesh forward`) makes a port here
reach a service on a node, as `ssh -L` does: a database, a dev server,
anything on TCP the node can connect to.

```sh
imux forward db1:5432                 # 127.0.0.1:5432 here is db1's own localhost:5432
imux forward db1:10.0.0.5:5432 15432  # a service db1 reaches, on 15432 here
imux forward --bind 0.0.0.0 web1:3000 # listened on every address here
```

It runs until Ctrl+C. Each connection made to the port here is a
stream of its own to the node (`/imux/mesh/forward/1`), which connects
to the service and copies the bytes both ways until either side ends.

A node forwards only where it says, and only for the role it names (an
admin's unless said):

```toml
[forward]
allow = ["localhost:5432", "127.0.0.1:*", "10.0.0.5:5432"]  # nothing until listed
role = "admin"                                             # or "operator"
```

Each connection is checked as a call is (`forward.connect`: the peer's
role, the request fresh and not replayed, its rate), then against
`[forward]`: the host as asked and its port must be listed (a host is
matched by the name asked, so list the names peers use). Every
connection is in the audit log; a peer has at most 64 at once through a
node. While one is open it is in the node's `mesh.transfers`, its bytes
both ways so far.

TCP only for now; a port there reaching one here (`ssh -R`), UDP and
Unix sockets are for later.

## Later

- The node's own key held in a YubiKey, as people's are ([PKI](pki.md)),
  so it cannot be copied off its machine (T5).
- The tree showing fleet-wide events (the store keeps them:
  `store.events {"topic":"mesh.event"}`).
