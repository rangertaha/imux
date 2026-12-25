# imux-mesh

`imux-mesh` is the mesh: imux sessions on many machines, over libp2p.
A node is `imux mesh` running as an extension of one session, with the
`admin` role. Peers are let in by their key's ID, or by a certificate
from the fleet's CA. Each peer has a role, and the session that owns the
panes checks it, as it checks its own services'. Every request a node
answers is audited.

It is part of the `imux` program (`imux mesh …`), built in by the `mesh`
feature (on by default). The crate also builds a program of its own,
`imux-mesh`, for its tests. It is published to crates.io with imux, from
v0.0.4 on; it builds against imux's fork of `libp2p-stream`
(`imux-libp2p-stream`, in `vendor/`).

The design and threat model are in [the mesh](../mesh.md); the
certificates in [the fleet's PKI](../pki.md); a walk through it in
[imux's own extensions](../mesh-service.md#mesh-imux-mesh). This page is
the crate's map: every module, command, setting and method.

![A node is an extension of one session; shell commands reach it at its door; peers reach it over libp2p](../diagrams/crate-imux-mesh-place.svg)

## Modules

| module | what it is |
|---|---|
| `cli` | `imux mesh`: the commands, and the extension serving `mesh.*` |
| `node` | the libp2p node: its swarm, calls, streams, channels, gossip, admission, the audit log |
| `wire` | what travels between nodes: requests and answers as Protobuf, framed by length; the stream protocols |
| `guard` | what a peer's request may do: fresh, not replayed, within its rate, its role, narrowing |
| `gate` | who a node tells anything: one check, wrapped round every protocol that talks by itself |
| `config` | `mesh.toml`: parsed, checked; the node's key; the state folder |
| `cert` | the fleet's certificates: made, signed, checked; revocation lists |
| `pki` | `imux mesh ca`, `key`, `login`, `cert` |
| `records` | where the trust records, the audit log, the chains and the configuration's copy are: imux's own database, or files with no keychain |
| `enroll` | enrollment codes, issuing and renewing node certificates |
| `invite` | invitations: two nodes made peers by a code |
| `handover` | a node's key changed, signed over to the new one by both keys, for its peers to follow |
| `vault` | the node's key: sealed to a YubiKey, in the store and the state folder, else in the keychain |
| `keychain` | the system's keychain, `imux-kernel`'s, as the mesh asks it |
| `identity` | keys and peer IDs, as libp2p writes them |
| `token` | keys on a token over PKCS#11: signing, ECDH, a chain read from a slot |
| `tokenkey` | the node's own key on a token: a key made at each start, a day's session certificate signed for it |
| `piv` | a YubiKey's PIV applet over PC/SC: keys made with policies, chains written (the `piv` feature) |
| `slotcert` | a chain kept in a PIV slot's X.509 certificate |
| `stored` | the mesh's records in imux store's database, the machine's own (`records`) as fallback |
| `trust` | the peers revoked and the CA's lists taken: only ever added to |
| `join` | what `mesh.join` and `mesh.leave` do to the configuration |
| `edit` | `imux mesh config`, `peer`, `join` on the command line |
| `remote` | `imux mesh run`, `stream`, `channel`, `cp`, `forward` from a shell |
| `files` | `imux cp`: content-defined chunks named by BLAKE3, shares, what lands and how |
| `forward` | `imux forward`: where a node forwards to and listens at, its listeners for `-R`, bytes piped |
| `door` | a socket beside the session's, where shell commands reach its node (Unix) |
| `tree` | `:mesh`, the mesh as a tree in a pane |

The library exports `Config`, `Peer`, `Node`, `Started`, `Ask`, `Answer`,
`Local`, `Here`, `Audit`, `LEAVE_WAIT`, `MOST_PER_PEER`, and `command`,
which gives the words that run `imux mesh ARGS` with this imux.

## Running it

A session runs its node as it runs any of imux's own extensions:

```sh
imux mesh enable     # with every session from now
imux mesh start      # in this session only
imux mesh status
```

`imux mesh` with no command is the node. It reads its configuration from
imux store's database while the store runs, else from `mesh.toml`. With
neither, the mesh is off and says why (`mesh.peers` answers `off`). With
its key sealed to a YubiKey and no `IMUX_PKCS11_PIN` in the session's
environment, it starts locked, and waits for `imux mesh unlock`.

The options before the command:

| option | what it does |
|---|---|
| `-t`, `--target SESSION` | the session (default: the one this runs in, else `0`); before or after the command's name |
| `--config FILE` | the configuration (default `~/.config/imux/mesh.toml`); one named that is not there is an error |
| `--key FILE` | the node's key, in a file (default: the system keychain's, or the one sealed to a YubiKey): used as it is, never sealed |
| `--imux PATH` | the imux program (default: beside this one, else `imux` on `PATH`; or `IMUX_BIN`) |

`--config` and `--key` go before the command (`imux mesh --key k id`);
`-t` goes anywhere. A shell command given either reaches the mesh as a
node of its own, not through its session's node.

## Commands

| command | what it does |
|---|---|
| `id` | print this node's peer ID (its key made when there is none) |
| `pnet-key` | print a new private network key (`swarm.key`) |
| `config show` / `config import [FILE]` | the configuration the node takes; a file kept in the store |
| `peer add NAME …` / `peer rm NAME` | a peer added, changed or taken away |
| `join …` / `leave` | join a mesh network; leave it |
| `invite NAME` / `accept CODE` | make two nodes peers by a code |
| `stream NODE [KIND]` | stdin and stdout on a pane's stream on another node |
| `channel NODE TOPICS…` | stdin and stdout on a channel to another node |
| `run NODE -- COMMAND…` | a command run on another node, as ssh runs one |
| `unlock` | open the node's sealed key: the PIN, then a touch |
| `key list` / `export` / `import` / `seal` | the node's own key |
| `key new` / `chain` / `slots` / `show` | a person's keys, in files or on a YubiKey |
| `ca init` / `sign` / `enroll` / `revoke` | the fleet's CA |
| `login` | a session certificate for this machine's key |
| `cert show FILE` | a chain's certificates, as JSON |
| `enroll CODE` | enroll this node with an issuing CA's node |

`config`, `peer`, `join`, `leave`, `invite`, `accept`, `ca enroll`,
`enroll` and `unlock` ask the session's node, so its session must run
it. The rest work alone.

### id, pnet-key

```sh
imux mesh id               # 12D3KooW…: for other nodes' allow lists
imux mesh pnet-key > ~/net.key
```

`pnet-key` prints 32 random bytes in the `swarm.key` form other libp2p
nodes read (`/key/swarm/psk/1.0.0/`, `/base16/`, the hex). Every node of
the network names the same file; keep it secret.

### config, peer

```sh
imux mesh config show                 # "# kept in: store", then the TOML
imux mesh config import               # mesh.toml kept in the store, and taken
imux mesh config import ~/other.toml
imux mesh peer add laptop --id 12D3KooW… --role operator --addr /ip4/10.0.0.2/udp/4001/quic-v1
imux mesh peer add laptop --role viewer   # changed: the rest kept
imux mesh peer rm laptop                  # disconnected at once
```

`peer add`:

| flag | what it gives |
|---|---|
| `NAME` | its name |
| `--id ID` | its peer ID (`imux mesh id` there); needed for a new peer |
| `--role ROLE` | `viewer`, `operator`, `admin` or `none` |
| `--addr MULTIADDR` | where to reach it; repeat for more |
| `--tag TAG` | its tags (the tree groups by the first); repeat for more |

What is given replaces what the peer had; the rest is kept. Two changes
at once are each made on the configuration as it is then. Without a
store, the change is written to `mesh.toml`.

### join, leave

```sh
imux mesh join --bootstrap /ip4/10.0.0.1/tcp/4001/p2p/12D3KooW… --pnet-key ~/net.key
imux mesh join --ca-root ecdsa:… --chain web1.chain --ca-most operator
imux mesh leave --forget-peers
```

| flag | what it gives |
|---|---|
| `--bootstrap MULTIADDR` | a node of the network to find the rest by (ends `/p2p/ID`); repeat for more |
| `--relay MULTIADDR` | a relay, for a node behind NAT; repeat for more |
| `--listen MULTIADDR` | where to listen; repeat for more (default: as before, else port 4001) |
| `--pnet-key FILE` | the network's private key (`imux mesh pnet-key`) |
| `--ca-root KEY` | the CA's root key, as `ca init` printed it |
| `--ca-most ROLE` | the most a CA-signed peer may be here (default `viewer`) |
| `--chain FILE` | this node's chain from that CA (`ca sign node`); needs `--ca-root` |
| `--mdns` | find peers on the LAN too |

The secrets are read from files; the private key is kept in the system's
keychain, the chain in imux's database (`kept:network-N`);
the configuration names them, and no answer repeats them. With no
`--listen` and none before, the node listens on port 4001: TCP with a
private key, QUIC without. `leave` takes the addresses, key and CA out
(`--forget-peers`: its peers too) and deletes both. Both restart
the node and wait up to 30 seconds for it. More in
[joining a network](../mesh-network.md#joining-a-network-and-leaving-it).

### invite, accept

```sh
imux mesh invite web1 --role operator          # prints imux-invite-1:…
imux mesh accept imux-invite-1:… --name laptop # on the other machine
```

| command | flag | default |
|---|---|---|
| `invite NAME` | `--role ROLE`: what it may do here | `viewer` |
| | `--minutes N`: how long the code works, 1 to 60 | 15 |
| `accept CODE` | `--name NAME`: its name here | the name it offers (the inviting host's) |
| | `--role ROLE`: what it may do here | `viewer` |

![An invitation: invite prints a code; accept adds the inviter there and tells it this node, signed](../diagrams/crate-imux-mesh-invite.svg)

The code (`imux-invite-1:` and base64) holds the inviting node's peer
ID, where it listens, a throwaway key's seed and the inviting host's
name. The inviting node lets the throwaway key through its allow list
for one request, `mesh.invited`, until it is used or the minutes pass.
`accept` adds the inviting node as a peer, then sends, as the throwaway
key, this node's ID, key and addresses, signed by this node's key over
both IDs and the throwaway key's. The inviting node checks it and adds
this one with the role it chose. Each side gives the other the role it
chooses. Keep the code like a password until it is used.

### stream, channel, run

```sh
imux mesh stream laptop -p 3                  # what pane 3 there writes
imux mesh stream laptop events                # its events as JSON lines
echo 'make test' | imux mesh stream ci -p 4 input
imux mesh channel hub 'crew.*'                # JSON lines both ways
imux mesh run laptop -- make test             # exit code: make's
imux mesh run -T laptop -- htop               # stdin too, the terminal raw
imux mesh run --cwd ~/src laptop -- ls
```

| command | argument or flag | what it gives |
|---|---|---|
| `stream NODE [KIND]` | `KIND` | `output` (default), `events`, `input`, or `gate` (opens a gated pane's program) |
| | `-p`, `--pane N` | the pane (default: the focused one there) |
| `channel NODE TOPICS…` | `TOPICS` | the topics, patterns too (`crew.*`); at least one |
| `run NODE -- COMMAND…` | `-T`, `--tty` | stdin to it too, the terminal raw meanwhile |
| | `--cwd DIR` | the folder there; one not there is refused |

`NODE` is a peer's name in the configuration. `output` and `events` are
a viewer's; `input` and `gate` an operator's. Each reaches the mesh
through its session's node, at its door, so many at once are one
connection to the peer. With no session's node to use, the command runs
a node of its own for the while.

`run` exits with the program's code. Interrupted here it exits 130
(`Ctrl+C`), 143 (`SIGTERM`) or 129 (a hangup); a failure of its own is
255. A node silent for 15 seconds is taken for gone.

### unlock, and the node's own key

```sh
imux mesh key seal --pkcs11 /usr/lib/x86_64-linux-gnu/libykcs11.so 9d
imux mesh unlock                     # the PIN asked (not shown), then a touch
imux mesh key list                   # the store's keys, the YubiKey, the state folder
imux mesh key export ~/web1.key      # open, to a new file (0600)
imux mesh key import ~/web1.key      # this node's from its next start
imux mesh key rotate                 # a new key, handed over to its peers
imux mesh key token --pkcs11 /usr/lib/libykcs11.so   # or: the key stays on the YubiKey (9e)
```

| command | argument | what it does |
|---|---|---|
| `key seal [SLOT]` | `SLOT`, default `9d`; `--pkcs11 MODULE` needed | seal the node's key to the key in that PIV slot; it leaves the keychain |
| `key list` | | the store's keys, the YubiKey they are sealed to, the ID whose key the keychain holds, and whether the state folder holds `key.sealed`, `key` or `key.moved` |
| `key export FILE` | `FILE`, made new | the node's key, open (mode 0600): to move it, or keep it safe |
| `key import [FILE]` | `FILE`; none: the key a rotation kept and could not put in place | that key made this node's, sealed when a YubiKey is set up, else in the keychain; its peer ID changes |
| `key rotate` | `--status` for how far it has got | a new key made, handed over to every peer by the running node, then put in place; peers follow it with what they let it do ([rotating](../mesh-records.md#rotating-a-nodes-key)) |
| `key token` | `--pkcs11 MODULE` needed, `--slot` (default `9e`); `--off` to stop | the node's own key kept on the token: it never leaves it, and signs a day's session certificate for a key the node makes at each start; prints the key for `ca sign node` ([PKI](../pki.md#a-node-s-own-key-on-a-yubikey)) |
| `unlock` | | with the key in the keychain: the keychain asked, then the node started. On a YubiKey: the PIN from `IMUX_PKCS11_PIN` or asked; given to the session's node (`mesh.unlock`), which opens its key and starts; with `key token`, makes its key for this run and has the token sign its session (a touch) |

`seal` opens the sealed key again (a touch) before the keychain lets go
of it, so a key that would not open is never the only one left. After
`import`, restart the node (`imux mesh stop; imux mesh start`). How the
sealing works is under [vault](#vault-token-piv-slotcert), and in
[where its records are kept](../mesh-records.md#where-its-records-are-kept).

![The node's key sealed to a YubiKey: kept sealed in the store and the state folder; opened with the PIN and a touch](../diagrams/crate-imux-mesh-sealed.svg)

### ca

Options of every `ca` command:

| option | what it gives |
|---|---|
| `--dir DIR` | the CA's folder (default `$XDG_STATE_HOME/imux/mesh/ca`) |
| `--pkcs11 MODULE` | the CA's key is on a token (a YubiKey: `libykcs11.so`), its PIN in `IMUX_PKCS11_PIN` |
| `--slot SLOT` | the key's PIV slot (`9a`, `9c`, `9d`, `9e`) or `id:HEX` (default `9c`) |

| command | flag | default | what it gives |
|---|---|---|---|
| `ca init` | `--root-slot SLOT` | | with `--pkcs11`: the root's slot on the token too (else in the keychain; with `--dir`, `root.key` in the folder) |
| | `--issuing` | | an issuing CA, for enrollment: its key in the keychain (with `--dir`, a file in the folder) whatever the token holds |
| | `--days N` | 1825 (30 with `--issuing`) | how long the CA's certificate lasts, 1 to 36500 |
| `ca sign node\|user NAME` | `--key KEY` | | their key: `ed25519:…`, `ecdsa:…`, or a node's peer ID (required) |
| | `--role ROLE` | `viewer` | `none`, `viewer`, `operator`, `admin` |
| | `--tags A,B` | all | the nodes it applies to; for a node, its own tags |
| | `--sessions A,B` | | the sessions it is an operator in |
| | `--open 'make test,cargo *'` | | the command lines it may open panes with |
| | `--publish A,B` | | the mesh topics it may publish |
| | `--days N` | 90 (node), 365 (user) | 1 to 36500 |
| `ca enroll NAME` | `--role ROLE` | `viewer` | the role its certificate gives |
| | `--tags A,B` | | its tags |
| | `--count N` | one code | codes for `NAME-1` … `NAME-N`, 1 to 1000 |
| | `--hours N` | 1 | how long the codes work, 1 to 24 |
| `ca revoke ITEM…` | | | serials (32 hex digits, as `cert show` gives them) or peer IDs |

```sh
imux mesh ca init                                   # prints [ca] root = "ecdsa:…"
IMUX_PKCS11_PIN=… imux mesh ca init --pkcs11 /usr/lib/libykcs11.so --slot 9c
imux mesh ca sign node web1 --key 12D3KooW… --tags web > web1.chain
imux mesh ca sign user alice --key ecdsa:… --role operator --open 'make test,cargo *'
imux mesh ca revoke 983d61a5f1d6223b93eaee7a862f258d
imux call mesh.revocations "$(jq -Rs '{text: .}' ~/.local/state/imux/mesh/ca/revocations)"
```

`ca init` makes P-256 keys (as a YubiKey holds them) and refuses a
folder that has a CA already. `ca sign` prints the chain, the new
certificate then the CA's. `ca revoke` adds to the folder's `revoked`
list, signs it again as `revocations` and says how to give it to every
node. `ca enroll` asks the session's node, which must have `[ca] issue`
set, and prints a name and a code a line.

### key: a person's keys

```sh
imux mesh key new alice.key                          # prints ecdsa:…
imux mesh key new --yubikey --slot 9a --name alice   # made on the YubiKey
imux mesh key chain put alice.chain --slot 9a        # kept in 9a's certificate
imux mesh key chain show --pkcs11 /usr/lib/x86_64-linux-gnu/libykcs11.so --slot 9a
imux mesh key slots                                  # what each slot holds
imux mesh key show alice.key                         # its public key
```

`key` takes `--pkcs11` and `--slot` as `ca` does (`--slot` default `9c`:
give `9a` for a person's key).

| command | flag | default | what it gives |
|---|---|---|---|
| `key new [FILE]` | `FILE` | | a P-256 key in a new file (mode 0600); not with `--yubikey` |
| | `--yubikey` | | make it on the YubiKey in `--slot`: it never leaves it |
| | `--name NAME` | the slot's | its name in the slot's certificate |
| | `--pin-policy` | `once` | `never`, `once`, `always` |
| | `--touch-policy` | `always` | `never`, `always`, `cached` (15 seconds) |
| | `--force` | | put it in place of a key the slot holds (that one gone for good) |
| | `--serial N` | | which YubiKey, when more than one is in |
| `key chain put FILE` | `--serial N` | | the chain kept in `--slot`'s certificate: the PIN and a touch |
| `key chain show` | `--pkcs11 MODULE` | | the chain in `--slot`, as JSON; no PIN |
| `key slots` | `--serial N` | | each of 9a, 9c, 9d, 9e: a key, made there or not, its subject, its chain |
| `key show [FILE]` | | | a key's public key: a file's, or a token's with `--pkcs11` |

`key new --yubikey`, `key chain put` and `key slots` talk to the YubiKey
over PC/SC and need imux built with the `piv` feature. They use the
YubiKey's management key: the factory one, or `IMUX_PIV_MGM` as hex.

### login

```sh
imux mesh login --user-key alice.key --user-chain alice.chain
imux mesh login --pkcs11 /usr/lib/x86_64-linux-gnu/opensc-pkcs11.so --slot 9a
```

| flag | default | what it gives |
|---|---|---|
| `--user-key FILE` | | the person's key (`key new`); not needed with `--pkcs11` |
| `--user-chain FILE` | the chain in the token's slot, with `--pkcs11` | the person's chain (`ca sign user`) |
| `--hours N` | 8 | how long it lasts, 1 to 8760 |
| `--role ROLE` | `admin` | the role asked for, never more than the person's |
| `--out FILE` | imux's database, as `kept:session` | where the chain goes: what `[ca] chain` names |
| `--pkcs11`, `--slot` | `--slot 9c` | the person's key on a token |

It signs a session certificate for this machine's mesh key, named
`NAME@HOSTNAME`, and writes `[session, user, ca]`. Then
`imux call mesh.reload` presents it.

### cert show, enroll

```sh
imux mesh cert show web1.chain          # each certificate as JSON, leaf first
imux mesh cert show kept:session        # the one login kept
imux mesh join imux-enroll-1:…          # on a server
```

`enroll CODE` connects to the issuing node as the code's throwaway key,
sends this node's ID and key signed, takes the chain back and joins
with it (`mesh.join`: the root, the chain, the issuer as `[ca] issuer`
and as a bootstrap node). It prints the certificate's name, tags and
role. See [enroll](#enroll-invite).

## Configuration: mesh.toml

`~/.config/imux/mesh.toml` (under `$XDG_CONFIG_HOME` when set). While
imux store runs, the store keeps the same fields as JSON, and the file
is the fallback ([where its records are kept](../mesh-records.md#where-its-records-are-kept)).
Unknown keys are refused, in every table.

```toml
listen = ["/ip4/0.0.0.0/udp/4001/quic-v1"]
bootstrap = ["/dns4/hub.example.com/udp/4001/quic-v1/p2p/12D3KooW…"]
subscribe = ["message", "build.done"]
share = ["build.done"]

[peer.laptop]
id = "12D3KooW…"
role = "operator"
addr = ["/ip4/10.0.0.2/udp/4001/quic-v1"]
tags = ["home"]

[peer.ci]
id = "12D3KooW…"
role = "operator"
sessions = ["build"]
open = ["make test", "cargo *"]

[ca]
root = "ecdsa:…"
most = "operator"
chain = "kept:session"
```

Top level:

| setting | default | what it does |
|---|---|---|
| `listen` | none | multiaddrs to listen on; none, it listens on nothing |
| `bootstrap` | none | nodes to find peers through (Kademlia), each ending `/p2p/ID` |
| `relays` | none | relays to be reached through behind NAT, each ending `/p2p/ID` |
| `relay` | `false` | serve as a relay, for allowed peers only |
| `mdns` | `false` | find allowed peers on the LAN |
| `pnet` | none | a private network key: a file, or `keychain:NAME` (`mesh.join`'s); TCP only (a QUIC `listen` is refused) |
| `subscribe` | none | mesh topics taken from peers allowed to publish them, published here as `mesh.event.TOPIC` |
| `share` | none | this session's events sent to the mesh, by topic |

`subscribe` and `share` name topics, words joined by dots, no patterns.

An address is `/ip4/HOST/udp/PORT/quic-v1`, `/ip4/HOST/tcp/PORT` or
`/ip4/HOST/tcp/PORT/ws`, with `/ip6`, `/dns`, `/dns4` or `/dns6` in place
of `/ip4` (`listen` takes an IP only). `/p2p/ID` after it names the node,
and `/p2p-circuit/p2p/ID` after that, a node behind it.

`[peer.NAME]`:

| setting | default | what it does |
|---|---|---|
| `id` | required | its peer ID; two peers with one ID are refused |
| `role` | `viewer` | `viewer`, `operator`, `admin`, or `none` (it connects, calls nothing) |
| `addr` | none | where to reach it; none, it is looked up through the bootstrap nodes |
| `rate` | 20 | its requests that act, a second |
| `burst` | 40 | how many of those at once |
| `reads` | 5 × `rate` | its calls as a viewer (which change nothing), a second |
| `reads_burst` | 5 × `burst` | how many of those at once |
| `sessions` | all | the sessions it is an operator in; a viewer elsewhere |
| `open` | any | the command lines it may open panes with; then it types only into its own panes |
| `typing` | 4096 | bytes a second it may type (a burst is sixteen seconds' worth) |
| `publish` | none | mesh topics it may publish here, patterns (`*` for all) |
| `channels` | none | topics of a channel kept open to it, bridged to this session |
| `tags` | none | its tags; the tree groups by the first |

Rates must be above 0, bursts at least 1. A line of `open` is a program
by name and its words exactly; a last `*` allows more arguments
(`make *`), a `*` anywhere else is refused.

`[ca]`, admission by certificate ([admission](../pki.md#admission)):

| setting | default | what it does |
|---|---|---|
| `root` | required | the root's public key (`ecdsa:…` or `ed25519:…`) |
| `most` | `viewer` | the most a certificate gets here (`none` too) |
| `tags` | none | this node's tags: a certificate for other tags is not for it |
| `chain` | none | this node's own chain, shown to the peers it reaches: a file, or `kept:NAME` in imux's database; a renewed one is written there |
| `wait` | 10 | seconds a stranger has to present its chain |
| `revocations` | none | a CA's revocation list to start with |
| `issue` | none | an issuing CA's folder: this node signs certificates for enrollment and renewal |
| `issuer` | none | the peer ID of the node that issued this one's chain, to renew from |

`mesh.reload` takes peers, roles and topics at once; `listen`, `relay`,
`mdns`, `pnet`, `bootstrap` and adding or taking away `[ca]` take effect
at a restart, and its answer says which.

## Methods it serves

To its session, as `imux call METHOD PARAMS` or from a service:

| method | role | parameters | what it does |
|---|---|---|---|
| `mesh.peers` | viewer | | this node's ID, where it listens, each peer (name, ID, role, tags, addresses, connected); `off` when off |
| `mesh.call` | viewer | `node, method, params?, role?` | a method of another node, with at most the caller's role |
| `mesh.publish` | operator | `topic, data` | an event on the mesh, signed by this node; not `revoke` or `revocations` |
| `mesh.say` | operator | `text` | a message every node's bar shows (topic `message`) |
| `mesh.config` | operator | | the configuration: `config` (JSON), `toml`, and where it is `kept` |
| `mesh.configure` | admin | `config` or `toml` | checked, kept, taken |
| `mesh.peer` | admin | `name, id?, role?, addr?, tags?` or `name, rm: true` | a peer added, changed or taken away |
| `mesh.join` | admin | `bootstrap?, relays?, listen?, mdns?, pnet_key?, ca_root?, ca_most?, chain?, issuer?, peers?` | a network joined; secrets given as text |
| `mesh.leave` | admin | `forget_peers?` | the network left |
| `mesh.reload` | admin | | the configuration read again; the node started when off |
| `mesh.revoke` | admin | `peer, why?` | a peer revoked here for good, and told on `revoke` |
| `mesh.revocations` | admin | `text` | a CA's revocation list taken, when it checks out and is newer |
| `mesh.invite` | admin | `name, role?, minutes?` | an invitation's `code` |
| `mesh.enrollment` | admin | `name, role?, tags?, count?, hours?` | enrollment `codes`, each `{name, code}` |
| `mesh.unlock` | admin | `pin` | the sealed key opened, the node started |
| `command.mesh` | viewer | | `:mesh`: the tree opened, or focused |

```sh
imux call mesh.call '{"node":"laptop","method":"pane.list"}'
imux call mesh.say '{"text":"deploying at 5"}'
imux call mesh.revoke '{"peer":"ci","why":"key leaked"}'
```

`:mesh` shows peers grouped by their first tag, each connected or not
and its role. `j`/`k` (or the arrows) move, `Enter` or `l` opens (a node:
its panes, asked then; a pane: watched in a pane of its own), `h`
closes or goes up, `g`/`G` go to the top and the end, `r` asks again,
`q` closes it. A node's line ends with the newest fleet-wide event it
sent (`mesh.event.TOPIC`, signed by it) and its time (UTC); opened, its
last five are listed above its panes. The extension keeps each node's
last 20 as they come, and takes what the store kept
(`store.events`) when the tree first draws.

The agents' MCP tools reach these through imux: `mesh_status`,
`mesh_join`, `mesh_leave`, `mesh_call`, `mesh_run`, `mesh_copy`, `mesh_forward` and
`mesh_transfers` ([MCP](../mcp.md)).

## Events it publishes

| topic | when | data |
|---|---|---|
| `mesh.audit` | each request answered or refused | who (`peer`, `id`), `method`, `pane`, how it went |
| `mesh.peer` | a peer's state changed | `name, id, connected, addr, until, at_ms` |
| `mesh.event.TOPIC` | an event from the mesh, its author allowed to publish it | `from, id, data` |

The bar shows `⌨ PEER → pane N` while a peer types (10 seconds), and
`✉ FROM: TEXT` for a `message` (30 seconds). A node joined by invitation
is a notice.

## Between nodes

![A peer's request passes the gate, the guard and the session's own role check, and is audited](../diagrams/crate-imux-mesh-request.svg)

The protocols (`wire`):

| protocol | carries |
|---|---|
| `/imux/mesh/call/0` | a request and its answer (request-response) |
| `/imux/mesh/stream/output/1` | what a pane's program writes |
| `/imux/mesh/stream/events/1` | a pane's events, as JSON lines |
| `/imux/mesh/stream/input/1` | typing into a pane: an operator's |
| `/imux/mesh/stream/gate/1` | opening a gated pane's program |
| `/imux/mesh/stream/0` | the older stream protocol, any kind |
| `/imux/mesh/run/1` | `imux mesh run`: output, exit, input, size and go frames |
| `/imux/mesh/channel/1` | a channel: JSON lines both ways |
| `/imux/mesh/kad/1.0.0` | the mesh's own Kademlia |

Gossip topics are `imux/TOPIC`. A request carries 16 random bytes (a
replay is refused), when it was made, the method, its parameters as JSON
and the role asked for.

A node calls itself on another node for four methods, which the guard
never lets a peer call otherwise:

| method | what it does |
|---|---|
| `mesh.cert` | a chain presented: a peer admitted by certificate |
| `mesh.invited` | an invitation used ([invite](#enroll-invite)) |
| `mesh.enroll` | an enrollment code used |
| `mesh.renew` | a chain renewed by its issuer |

Every other `mesh.*` and `store.mesh.*` method is refused to a peer,
whatever its role. Methods that read the person's own records
(`input.history`, `input.read`, `input.replay`, `store.typed`,
`note.list`, `note.read`, `store.notes`, `operator.read`, and
`store.events` of those topics) take an admin from a peer.

Limits:

| limit | value |
|---|---|
| a request's age, either way | 30 s |
| a request / an answer | 1 MiB / 32 MiB |
| a gossiped event | 64 KiB |
| connections a peer holds here | 4 |
| pane streams a peer has open here | 32 |
| runs a peer has going here | 16 |
| channels a peer has here (open, or waiting a minute to come back) | 16 |
| topics a channel names | 16 |
| a peer's addresses kept | 16 |
| the audit log in the database | its last 32 MiB |
| the audit log's file, with no keychain, before it moves to `audit.log.1` | 16 MiB |
| a renewal asked of the issuer | once an hour at most |

## The modules in more detail

### node, wire

`Node::start` makes the swarm: QUIC and TCP, or TCP alone with a pnet
key; the allow list (off with `[ca]`), connection limits,
request-response for calls, streams, identify, Kademlia, the relay
client and DCUtR, a relay server (`relay = true`), mDNS (`mdns = true`)
and gossipsub. It gives back `Started`: a sender of `Ask`s,
its peer ID and where it listens. The extension asks it things (`Ask`:
a call, a stream opened, a publish, a revocation, a reload, the peers,
an invitation, enrollment codes, leave, stop); it asks its session
things back (`Local`: a peer's call made with its role, an audit entry,
revocations to keep, a peer's state, a node invited, typing, an event).

### guard, gate

`gate` decides who is let in at all, in one place. A node without `[ca]`
closes a stranger's connection before it says anything. With `[ca]` a
stranger may connect, to present its chain within `wait`; meanwhile
every protocol that talks by itself (Kademlia, gossip, identify,
relaying, hole punching) holds its connection shut, and the guard
refuses every call but `mesh.cert`. A peer barred (revoked, by key or
by a certificate it held) is let in by nothing.

`guard` checks each request before it runs: fresh and not seen, within
the peer's `rate` or `reads`, never a node's own method, the role the
peer's or lower. A narrowed operator (`open`) may give `pane.open` and
`pane.popup` only `command`, `kind`, `hold`, `name`, `split`, `beside`,
`size` and `gate`, and may type into, close and focus only the panes it
opened. Its typing is held to `typing`.

### cert, pki

![The root signs a CA; a CA signs nodes and people; a person signs session certificates](../diagrams/crate-imux-mesh-chain.svg)

A certificate is imux's own, Protobuf, base64 as text: its kind (`ca`,
`node`, `user`, `session`), a 16-byte serial, a name, the subject's key,
a role, tags, `sessions`, `open`, `publish`, its dates and its issuer's
key by hash, signed by the issuer. A chain is a certificate a line,
leaf first. `cert::check` takes a chain up to the root; a revocation
list holds serials and keys, signed by the CA. The format and the checks
are in [what a certificate is](../pki.md#what-a-certificate-is) and
[revocation, expiry, renewal](../pki.md#revocation-expiry-renewal).

### enroll, invite

![Enrollment: codes from the issuing node, one used on each server, a certificate back, renewed from the issuer](../diagrams/crate-imux-mesh-enroll.svg)

An enrollment code (`imux-enroll-1:`) holds the issuer's peer ID, where
it listens, the root's key and a throwaway key's seed. The issuer keeps
what the certificate is to hold (name, tags, role); the code holds none
of it, and works once within its hours (1 by default, 24 at most).
Certificates it signs last 90 days. A node renews when a third of its
certificate's time is left, from the issuer named in `[ca] issuer`; the
issuer signs the same certificate again with new dates only, for a chain
an issuing CA (named `issuing`) under the root signed, never one the
fleet's CA signed by hand. More in [enrollment](../pki.md#enrollment).

An invitation code (`imux-invite-1:`) is the same shape for two nodes
with no CA: see [invite, accept](#invite-accept).

### vault, token, piv, slotcert

`vault` keeps the node's key sealed to a YubiKey. A sealed key is text,
`imux-sealed-1:piv:SLOT:` and in base64 a throwaway P-256 public key, a
24-byte nonce and the key sealed with XChaCha20-Poly1305 under the
secret that key agrees with the token's (ECDH), its name bound in.
Sealing needs only the token's public key; opening needs the token: its
PIN and a touch. The state folder's `unlock` names the module, the slot
and the token key's point (no secret). With no `unlock`, the node's key
is the system keychain's (`keychain`: asked on a thread of its own, and
only so long, since a locked one waits for the person).

`token` signs and agrees secrets with a key on a token over PKCS#11
(`cryptoki`). A slot is `9a`, `9c`, `9d`, `9e` (object IDs 1 to 4, as
`libykcs11` numbers them) or `id:HEX` for any token. The token's ECDSA
signature (`r‖s`) is made DER, as libp2p checks it.

`piv` (feature `piv`) makes keys on a YubiKey with PIN and touch
policies, and writes a slot's certificate. `slotcert` is that
certificate: X.509, self-signed by the slot's key, the chain in its
Netscape Comment extension after `imux-chain-1`. Any PIV tool reads it;
reading needs no PIN.

### stored, trust, join, edit

`stored` keeps the configuration, revocations, peers' state, doors and
sealed keys in imux store's database (`store.mesh.config`,
`configure`, `trust`, `trusted`, `peers`, `door`, `doors`, `keys`,
`seal`, `sealed`), and the machine's own copy (`records`) always, never
older than the store.
`trust` is the revocations: only ever added to, read from the store and
the machine's own and joined, so no write loses one. `join` makes a
network's change to the configuration, its key put in the keychain and its
chain in the database; `edit` is
the command line for `config`, `peer` and `join`.

### remote, door

`remote` is what runs from a shell: `run`, `stream`, `channel`, and the
throwaway nodes of `accept` and `enroll`. It knocks first at the door of
its session's node (`NAME.mesh` beside the session's socket, which only
its owner can open): one JSON line, `{"as": PEER-ID, …}` with `ping`,
`call` or `open`, answered `{"Ok": …}` or `{"Err": "why"}`. A node of
another key turns it away. With no door to use, it starts a node of its
own, listening on nothing.

## Files it keeps

In the state folder, `$XDG_STATE_HOME/imux/mesh` (else
`~/.local/state/imux/mesh`):

| file | what it holds |
|---|---|
| `node.id` | the ID whose key the system's keychain holds: a machine with no YubiKey set up |
| `node.next` | a rotation's new key until it is in place: its ID, or itself sealed |
| `key.moved` | the open key of an older imux, moved to the keychain: yours to delete |
| `key.sealed` | the node's key sealed to a YubiKey |
| `unlock` | which token's key opens it (no secret) |
| `config.json` | with no keychain: the store's configuration, copied. Else in imux's database |
| `revoked`, `revocations`, `handovers` | with no keychain: the peers revoked here, a peer ID a line; the CA's lists taken; peers' new keys. Else in imux's database |
| `audit.log`, `audit.log.1` | with no keychain: the audit trail, a JSON line a request. Else in imux's database |
| `session.chain`, `network-N.chain` | with no keychain: the chains kept as `kept:session` (`login`'s) and `kept:network-N` (a joined network's), mode 0600. Else in imux's database |
| `ca/` | the CA's folder by default: `ca.id` and `root.id` (whose keys the keychain holds), `ca.cert`, `revoked`, `revocations`; a CA folder `--dir` names has its keys as files, `ca.key` and `root.key` |

## Features

| feature | what it adds |
|---|---|
| `piv` | `key new --yubikey`, `key chain put`, `key slots`: the YubiKey over PC/SC (needs `libpcsclite-dev` on Linux to build) |

In the `imux` crate, `mesh` (default) builds the mesh in, and `piv`
turns on this crate's `piv`. Without `mesh`, `imux mesh` says it was
built without it.

## Over WireGuard, on trial

With the `wireguard` feature, which no release has, a node whose mesh.toml
says `wireguard = true` reaches its peers over WireGuard instead of libp2p:
all of them, so every node has to. `mesh.peers` says which, as `over`.

```sh
cargo build --features wireguard
```

It listens on one UDP address, and any number of TCP ones, each an IP
address written as before (`/ip4/…/udp/4001/quic-v1`, `/ip4/…/tcp/443`).
Calls, streams, runs, files, forwards, certificates and `pnet` work as they
do over libp2p. WebSocket addresses are not called.

Events go from peer to peer, each signed by the node it is from, and every
node passes on the ones it has not seen. A hub that is let hear an event can
read it. A node that connects is told the CA's revocation lists it may have
missed, until it has them. A single `revoke` said while it was away it does
not get: with a CA, revoke with `imux mesh ca revoke`.

With `mdns = true` a node says every 15 seconds, to the local network (UDP,
239.192.77.88 port 47788), that it is there. Only nodes that know its ID can
tell whose packet it is; to others it is random.

A server that joins with a code (`imux mesh join CODE`) needs no `pnet` key:
it shows the code's key as it calls, and is sent the network's key with its
certificate. Until then it can do nothing else, and a used code gets no
answer.

A caller is a stranger until the node lets it in. Strangers have 128 places
together and eight from one address (an IPv6 /64 counts as one), they may
only show who they are, and one that stays silent goes after 30 seconds.
When many call at once, each has to show it is at the address it says, so
packets from made-up addresses take no one's place.

`bootstrap` and `relays` both name hubs. A node stays connected to its hubs
and tells them where it is. To reach a peer it has no address for, it asks
them, calls it through one with `relay = true` at once, and both ends try the
straight way meanwhile: the connection moves over when it opens, and back to
the hub after twelve seconds of silence. A hub passes on sealed packets, which
it cannot open, between the peers it lets in. TCP is tried a second after UDP;
it is not made to look like HTTPS. `mesh.peers` gives the way to each peer as
`at`.

The code is in `src/wg`: `vouch` (the node's key vouches for the one its
tunnels use, for a day), `who` (asking a node for that, answered only to
those who know its ID), `tunnels` (WireGuard, with no input or output of its
own), `link` (QUIC inside the tunnels), `tcp` (their packets where UDP is blocked),
`lan` (peers on the local network), `net` (who each peer is, calls and
streams), `net::events` and `net::hub` (hubs, from either side). What a peer may do is decided where it was, in `node`.
