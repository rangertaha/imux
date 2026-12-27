(joining-a-network-and-leaving-it)=
# On a mesh: joining, channels, files and ports

A node joins a network in one step: `imux mesh join` (or `mesh.join`,
or an agent's `mesh_join`) adds the network's addresses (`--bootstrap`,
`--relay`), its private key (`--pnet-key FILE`), its CA (`--ca-root`,
`--ca-most`) with this node's chain (`--chain FILE`), and with
`mesh.join`'s `peers`, peers named outright. The secrets are read from
files, never typed where `ps` shows them. The private key goes to the
system's keychain, the chain to imux's encrypted database, and the
configuration, in the store or in mesh.toml, names them
(`pnet = "keychain:network-N"`, `chain = "kept:network-N"`). A machine with no
keychain takes the private key in a file of yours: `pnet = "PATH"` in
mesh.toml. No answer repeats a secret. With no `--listen` and none before, the node
listens on port 4001: UDP, unless `--listen` says otherwise.

`imux mesh leave` takes the network out again: its addresses, key and
CA, and with `--forget-peers` its peers. It deletes the secrets
its configuration names, never another session's; a join that fails
deletes those it wrote.
Both restart the node, since where it listens, its key and its CA are
taken only at a start. The node's own key and where it listens stay.
Both need an admin, as `mesh.configure` does.

```sh
imux mesh pnet-key > ~/net.key          # once, for the whole network
imux mesh join --bootstrap /ip4/10.0.0.1/udp/4001/quic-v1/p2p/12D3KooW... --pnet-key ~/net.key
imux mesh leave
```

![imux: join, recorded](casts/join.svg)

# Channels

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

## A cluster in containers

`make cluster` (`examples/cluster/cluster.sh`, `NODES=3`) starts
containers, each an imux session with a mesh node (this build's
binaries, mounted), joined over the mesh to session `cluster` on this
machine, each keeping a channel of `crew.*` open to it. Its keys and
configuration are its own (`target/cluster`). `make cluster-test` checks
it: each node's `crew.hello` heard here, the host's `crew.back` heard in
each node, a command run in each node over the mesh. `make
cluster-down` stops it. `make cluster-hub-test` is a test of its own: two
nodes on networks that cannot reach each other, joined through a hub,
with commands and `imux mesh proxy` across it, also after the hub
restarts and after a node loses its network. The crew runs across it too
([crews](agent-crews.md#across-a-cluster)).

![Three nodes in containers joined to the session here: the mesh's tree, crew.hello from each, a command in each, a node stopped and back](casts/cluster.svg)

The tree on the right is `:mesh`: a node stopped leaves it at once (its
node closes its connections as it ends) and comes back when started.
`make cluster-cast` records it again, with a cluster of its own; `make
casts` leaves it out, as it starts containers.

Each step is reviewed against this document before it merges; a change
to a default is a change to this document first.

Files between nodes: [imux cp](mesh-files.md). Ports: [imux forward](mesh-ports.md).
