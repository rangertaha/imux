# Mesh: imux mesh

Sessions on other machines, reached over WireGuard instead of SSH (inside
imux: nothing to install, no root), encrypted and authenticated by each
node's key.
The design and threat model come first: [docs/mesh.md](mesh.md).
This is its first step: static peers, calls both ways.

![imux: mesh, recorded](casts/mesh.svg)

```sh
imux mesh id          # this machine's peer ID (its key made, mode 0600)
```

```toml
# ~/.config/imux/mesh.toml (taken into imux store's database when it
# runs; none in either, and the mesh is off)
listen = ["/ip4/0.0.0.0/udp/4001/quic-v1"]

[peer.laptop]                       # may type here
id = "12D3KooW…"
role = "operator"
addr = ["/ip4/10.0.0.2/udp/4001/quic-v1"]

[peer.ci]                           # an operator, narrowed
id = "12D3KooW…"
role = "operator"
sessions = ["build"]                # an operator in session build only
open = ["make test", "cargo *"]     # opens panes with these command lines only

[peer.dash]                         # watches only (the default role)
id = "12D3KooW…"
reads = 25.0                        # reads a second (default 5 × rate)
```

```sh
imux mesh enable      # with every session from now (imux mesh start: this one)
```

Then `imux call mesh.call '{"node":"laptop","method":"pane.list"}'`
calls a method of that node's session. What a peer may do is decided by
the node that owns the panes: a connection from a peer not in its
`mesh.toml` is closed before it says anything; each call is made with
the peer's role (at most the caller's, too), so the session refuses a
viewer's typing just as it refuses a viewer service's; stale (over 30 s)
and replayed requests are refused, each peer held to its rates (a call
made as a viewer, which changes nothing, counts among its `reads`; one
that acts, among its `rate`), and no
node calls a third for a peer. An operator can be narrowed: `sessions`
names where it is one (elsewhere it is a viewer); `open` names the
command lines it may open panes with, word for word (`make test`: that
and nothing more; `cargo *`: cargo with any arguments, which can make a
program run anything, so it is said; a program by name, not a path),
with no `cwd`, `env` or other parameter that changes what runs, and then it may type only into the panes it opened and do
nothing else an operator may. What a peer types is held to `typing`
bytes a second (default 4096), and a notice says who is
typing where (`mesh: ci types into pane 4`), again only after five
minutes of quiet there. Every request answered is published as
`mesh.audit` (which `imux store` keeps a copy of), and always kept in
imux's own encrypted database, its last 32 MiB (`imux mesh audit -n 50`
prints its last lines): who, which method, which pane, how it went, never what was
typed or read. `mesh.peers` lists this node's ID, where
it listens and its peers.

A pane's streams reach across too, as bytes, on streams of their
own:

```sh
imux mesh stream laptop -p 3              # what pane 3 there writes, here
imux open -- imux mesh stream laptop -p 3 # ...in a pane of its own
echo 'make test' | imux mesh stream ci -p 4 input   # typed into it
imux mesh stream laptop events            # its title, bell, exit as JSON
```

`output` and `events` are a viewer's; `input` an operator's (a narrowed
one's only into its own panes), held to its `typing` rate.

A command runs on another node as ssh runs one: in a pane of its own
there (you can watch it), its output here, its exit code this one's.
The node there does it all in one stream, and the command reaches the
mesh through its session's node (its door, `NAME.mesh` beside the
session's socket), so many runs at once from one machine are one
connection to a peer, with no handshake each.
A fleet node with `mesh = "PEER"` is reached this way, so `imux dag`
tasks and agents run on mesh nodes unchanged.

```sh
imux mesh run laptop -- make test      # exit code: make's
imux mesh run --tty laptop -- htop     # stdin too, the terminal raw
imux mesh run --cwd ~/src laptop -- ls # a folder there: one not there is refused
```

Its output comes out as the program wrote it, byte for byte (without
`--tty`, nothing echoed, the terminal's `\r\n` made `\n` again). A
program killed there, or the command interrupted here, exits with 128
and the signal, as a shell says it. The pane there is the node's own:
it closes when the command goes, and with the node if that ends first.
A node silent for 15 seconds is taken for gone
([the mesh's build order](mesh.md#build-order) has the protocol).

`:mesh` opens the mesh as a tree, for hundreds of nodes: peers grouped
by their first tag (`tags = ["prod"]` in mesh.toml), each with whether it
is connected and its role here; Enter on a node asks it for its panes,
Enter on a pane watches it here in a pane of its own (`j`/`k` move, `h`
closes, `r` asks again, `q` quits). Each node shows the newest
fleet-wide event it sent (`mesh.event.*`) and when; opened, its last
five above its panes. Those before the tree opened come from the store,
when one runs.

Finding peers, beyond fixed addresses: all named by the owner, never
found by strangers.

```toml
bootstrap = ["/dns4/hub.example.com/udp/4001/quic-v1/p2p/12D3KooW…"]  # hubs
relays = ["/dns4/relay.example.com/udp/4001/quic-v1/p2p/12D3KooW…"]   # behind NAT
mdns = true                     # allowed peers on the LAN (default off)
relay = true                    # serve as a relay for allowed peers
pnet = "~/.config/imux/mesh/swarm.key"   # imux mesh pnet-key > it
```

A peer with an `id` and no `addr` is looked up through the bootstrap
nodes (they hold peer IDs and addresses, nothing else). A node behind NAT
names a relay and is reached through it by those that name the same one,
by its `id` alone, and the connection is made direct when it can be.
A bootstrap node or relay lists the nodes that use it as its peers, with
no rights needed there: `role = "none"` lets a peer connect and call
nothing. The nodes need not list it: naming it in `bootstrap` or
`relays` lets it in. A node that cannot join one says so in its log, and
in `mesh.peers` under `hubs`: the hub is not running or does not list the
node, or it was named in `relays` and has no `relay = true`. With
`pnet`, a stranger cannot finish even a handshake.

Events across the fleet travel by gossip, each signed by its author; a
node takes one only from a peer it lets publish that topic, and only
the topics it subscribes to:

```toml
subscribe = ["message", "build.done"]   # taken, as mesh.event.TOPIC here
share = ["build.done"]                  # this session's events, sent out

[peer.laptop]
id = "12D3KooW…"
publish = ["message", "revoke"]         # what it may publish here
```

```sh
imux call mesh.say '{"text":"deploying at 5"}'     # a notice on each node that takes `message`
imux call mesh.publish '{"topic":"build.done","data":{"ok":true}}'
imux call mesh.revoke '{"peer":"ci","why":"key leaked"}'   # here, and told
imux call mesh.reload                               # the configuration read again
```

The mesh's records are kept in imux's own encrypted database, on every
machine with a keychain: the revocations, the audit trail and this node's
chains. While `imux store` runs, they are in the store's too, with the
configuration (mesh.toml is taken in the first time, when the store has
none, and is from then on only the fallback), each peer's last state, and
where each session's node takes the machine's shell commands. Without a
store, the machine's own are used; one that comes up later takes them
over. With no keychain, as on most servers, the machine's own are files in
`$XDG_STATE_HOME/imux/mesh`.

The node's key is in the system's keychain, or on a machine with a YubiKey
sealed to it, opened with a touch and its PIN (`imux mesh key
seal|list|export|import`, `imux mesh unlock`,
[where its records are kept](mesh-records.md)). Or the key can stay on the
YubiKey itself, vouching a day at a time for a key the node runs with
(`imux mesh key token`, [PKI](pki.md#a-node-s-own-key-on-a-yubikey)). The
CA's key is in the keychain, or a file in the folder `--dir` names; a
person's is a file. Either can be on a YubiKey.

```sh
imux mesh config show                               # what the node takes, as TOML
imux mesh config import                             # mesh.toml kept in the store again
imux mesh peer add laptop --id 12D3KooW… --role operator --addr /ip4/10.0.0.2/udp/4001/quic-v1
imux mesh peer rm laptop                            # disconnected at once
imux call store.mesh.peers                          # each peer as last seen
```

Two machines become peers without either's ID copied by hand with an
invitation: `imux mesh invite NAME` prints a code that works once, for
15 minutes unless `--minutes` says otherwise (60 at most), and `imux
mesh accept CODE` on the other machine adds each node to the other. Each
side gives the other the role it chooses (`--role`, a viewer unless
said). The code holds no node's key, only a throwaway one good for that
one exchange, and the inviting node checks that the joining node signed
it with its own key. Keep it like a password until it is used.

```sh
imux mesh invite web1 --role operator               # here: prints imux-invite-1:…
imux mesh accept imux-invite-1:… --name laptop      # on web1: laptop a viewer there
```

For many nodes and people, certificates replace the lists: a fleet CA
signs nodes' and people's keys with their roles and limits, and a node
with `[ca] root = "…"` lets in whoever presents a chain up to that root
([docs/pki.md](pki.md)):

```sh
imux mesh ca init                                   # a root and a CA; prints [ca]
imux mesh ca sign node web1 --key 12D3KooW… --tags web > web1.chain
imux mesh ca sign user alice --key ecdsa:… --role operator --open 'make test,cargo *'
imux mesh cert show web1.chain
imux mesh key new alice.key                         # a person's key; prints it
imux mesh login --user-key alice.key --user-chain alice.chain   # 8 hours here
imux mesh ca revoke 983d61a5f1d6223b93eaee7a862f258d   # by serial, or peer ID
imux call mesh.revocations "$(jq -Rs '{text: .}' ~/.local/state/imux/mesh/ca/revocations)"
```

Keys can live on a YubiKey instead of in files: `--pkcs11
/usr/lib/libykcs11.so --slot 9c` (the PIN in `IMUX_PKCS11_PIN`) on `ca`,
`key show` and `login`, and the token signs.

The CA's revocation list reaches every node by gossip, taken from anyone
since the CA's signature is what counts; a person revoked takes their
sessions with them.

A revocation ends the peer's access at once (its connections closed)
and for good ([kept](mesh-records.md) with the store off too), here and on
every node that lets the revoker publish `revoke` (named so in its
`publish`: `*` lets a peer publish events, never `revoke`). A CA's key
is revoked by the CA's own list, never by a peer's `revoke`. Nothing heard runs a
command by itself: a session reacts to `mesh.event.*` only as its own
config or extensions say.

```{toctree}
:hidden:

Fleet <fleet>
Networks <mesh-network>
Cloud <cloud>
Files <mesh-files>
Ports <mesh-ports>
Records <mesh-records>
```
