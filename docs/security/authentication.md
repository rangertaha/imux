# Authentication: who is calling

imux knows each caller by how it reached the session.

![Three ways in: the socket, a service, a mesh peer](../diagrams/security-authentication.svg)

## On this machine: the socket

A session listens on a Unix socket in a folder only its owner can open
(`$XDG_RUNTIME_DIR/imux`, or `IMUX_DIR`; mode 0700). Whatever connects through it,
`imux attach`, `imux call`, `imux mcp` and so an AI agent driving
imux, a program's `imux stream`, is the owner's, and is an `admin`.
The operating system's file permissions are the check: there is no
password, and nothing listens on the network.

## Services and scripts

A service joining the kernel says who it is with its manifest, and
gets the role the manifest names (`operator` unless it says). A Rune
script runs as the session's own in `main`, its hooks and its keys, and
as its caller when a command line or a call runs it
([Rune](../rune.md)).

## Across machines: mesh peers

A mesh node is its key: an Ed25519 libp2p key, its peer ID the hash of
its public half. QUIC (TLS 1.3) or Noise proves the other end holds the
key before anything is read, and a node accepts a peer only if it
knows it, one of two ways:

- **An allow list.** `mesh.toml` names each peer by its ID, with its
  role. Simple, for development and small fleets.
- **Certificates.** A fleet CA, its key on a YubiKey, signs each node's
  key and each person's. A node takes any peer whose chain leads to the
  CA, with the role the certificate carries ([PKI](../pki.md)).

A shared private-network key (`pnet`) can keep strangers from even
finishing a handshake.

## People, and keys on a YubiKey

A person's key lives on a YubiKey (PIV slot 9a). `imux mesh login` has
it sign a short session certificate for a key held in memory, with a
PIN and a touch; the key on the YubiKey never leaves it. A node's own
key can live on a YubiKey too (`imux mesh key token`): the node starts
locked, and `imux mesh unlock` has the YubiKey vouch for a day at a
time ([PKI](../pki.md)).

## When a key is lost

A peer taken off the allow lists, or a certificate revoked, ends its
access at the next connection, and current connections close when the
config is read again. A revocation can be gossiped so a whole fleet
hears it at once. `imux mesh key rotate` gives a node a new key its
peers follow.
