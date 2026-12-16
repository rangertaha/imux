(joining-a-network-and-leaving-it)=
# On a mesh: joining, channels, files and ports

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
binaries, mounted), joined over QUIC to session `cluster` on this
machine, each keeping a channel of `crew.*` open to it. Its keys and
configuration are its own (`target/cluster`). `make cluster-test` checks
it: each node's `crew.hello` heard here, the host's `crew.back` heard in
each node, a command run in each node over the mesh. `make
cluster-down` stops it. The crew runs across it too
([MCP](mcp.md#across-a-cluster)).

Each step is reviewed against this document before it merges; a change
to a default is a change to this document first.

# Files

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

# Port forwarding

`imux forward` (the same as `imux mesh forward`) makes a port here
reach a service on a node, as `ssh -L` does: a database, a dev server,
anything on TCP the node can connect to.

```sh
imux forward db1:5432                 # 127.0.0.1:5432 here is db1's own localhost:5432
imux forward db1:10.0.0.5:5432 15432  # a service db1 reaches, on 15432 here
imux forward --bind 0.0.0.0 web1:3000 # listened on every address here
```

It runs until Ctrl+C. On the command line, `:forward NODE:[HOST:]PORT
[LOCAL]` runs one in a pane of its own, named for it: it lasts as long
as the pane, and closing the pane stops it; the pane is in the session's
layout, so a session brought back (after a crash, or `imux kill --keep`)
forwards again. An agent does the same with
`mesh_forward`, and stops it with `close_pane` ([MCP](mcp.md)).

Each connection made to the port here is a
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

## The other way: a port there reaching a service here

`imux forward -R` is `ssh -R`: the node listens on a port, and each
connection made to it reaches a service on this machine.

```sh
imux forward -R web1:8080 3000        # web1's localhost:8080 reaches localhost:3000 here
imux forward -R web1:8080             # ... localhost:8080 here
```

A node listens only where its `[forward] listen` says (nothing until
listed), for the same role as above:

```toml
[forward]
listen = ["localhost:8080", "127.0.0.1:*"]
```

Every stream is still opened from here, so it works however `imux
forward` reaches the node. One (`forward.listen`, checked as a call is,
then against `listen`) asks the node to listen, and lasts as long as
the listener: Ctrl+C here closes the port there. The node says on it
when a connection comes, and a stream of its own (`forward.take`) takes
each one, which only the peer that asked may. A connection waits at
most 10 seconds to be taken, and 16 at most wait; a peer has at most 16
ports listened on at once. The listener is in the node's
`mesh.transfers` (`listen`) while it lasts, each connection too, and
each is in its audit log. `:forward -R …` and `mesh_forward` with
`reverse` do the same in a pane.

## Unix sockets

Either end, on either side, may be a Unix socket (`unix:PATH`, an
absolute path there; here, a path, made absolute from the folder you are
in), on Linux, macOS and the BSDs:

```sh
imux forward db1:unix:/var/run/postgresql/.s.PGSQL.5432 15432   # a port here, a socket there
imux forward box1:unix:/run/docker.sock ./box1-docker.sock      # a socket here, one there
imux forward -R web1:unix:/tmp/dev.sock 3000                    # a socket there, a port here
```

A node lists a socket by its exact path, in `allow` or `listen`:

```toml
[forward]
allow = ["unix:/var/run/postgresql/.s.PGSQL.5432"]
listen = ["unix:/tmp/dev.sock"]
```

A socket listened on, here or on the node, takes a path that is free:
a file there already is never replaced, and the socket's file is
removed when the forward stops. Forwarding a socket gives whoever
reaches the port all the socket gives (Docker's is root on that
machine): list one only for a role you would trust with that.

## UDP

`udp:` before the service forwards UDP; the end here is then a UDP port
too, and the node lists it as `udp:HOST:PORT` (or `udp:HOST:*`):

```sh
imux forward db1:udp:53 5353            # 127.0.0.1:5353 here is db1's own DNS
imux forward -R web1:udp:localhost:9000 9000
```

```toml
[forward]
allow = ["udp:localhost:53"]
listen = ["udp:localhost:9000"]
```

Each client (its address and port) is an association of its own: a
stream to the node, its datagrams kept whole, each answer sent back to
it, and a socket of its own on the node, so the service sees one peer a
client. An association quiet for a minute ends; a port listened on keeps
at most 256 clients at once. A name with an IPv4 address and an IPv6
one (`localhost`) is taken as its IPv4 one, as UDP has no handshake to
try both by.
