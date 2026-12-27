(where-its-records-are-kept)=
# Where the mesh keeps its records

While `imux store` runs, in its database (`store.mesh.*`): the
configuration (`mesh_config`: mesh.toml's own fields as JSON, taken from
the file the first time the store has none, then changed with
`imux mesh peer add|rm` (`mesh.peer`: made by the node, on the
configuration as it is then, so two at once each count), `imux mesh
config import` or `mesh.configure`, each checked as the file is and
taken at once); the revocations
(`mesh_trust`: the peers revoked here and the CA's lists taken, only
ever added to, joined with the machine's own); the audit trail (the
`mesh.audit` events); each peer's last state (`mesh_peer`: connected,
where, admitted until when); and each session's door (`mesh_door`,
which shell commands try first, a path outside the sockets' folder
never taken). Reading what grants access needs an operator, changing it
an admin. The machine keeps its own all the same, never older than the store:
a copy of the configuration the store holds (taken in place of mesh.toml
while mesh.toml says what it said when copied; a mesh.toml changed since
is the person's word), the revocations, every audit entry and this node's
own chains, in imux's own encrypted database (`kept/state.sqlite3`, where
layouts and notes are too; a revocation is a row of its own, only ever
added, so two sessions writing at once each add). A node that finds no store
(it stopped, is not up yet, or is another session's, waiting on the
database) takes these, and lets no peer back in that the store took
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
session's revocations too: it reads the machine's own again when they
change (looked at every second) and at each reload. A shell command's
own node (`imux mesh run` with no session's node to use) holds the same
revocations, the machine's own and the store's, and refuses to start when
they cannot be read. Each session's peers' states are forgotten as its
store starts and as it ends.

(the-node-s-key)=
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
`unlock`, which names the YubiKey's slot (no secret). `--key FILE` names
a key that is used as it is and never sealed.

A machine with no YubiKey set up keeps its key in the system's keychain,
as `mesh/node/ID`, and never in the store or an open file: GNOME Keyring,
KWallet or KeePassXC on Linux (the Secret Service), Keychain on macOS,
Credential Manager on Windows. The state folder's `node.id` says which ID
is the node's; a keychain that no longer holds its key is an error, never
a new node in its place. With the keychain locked, the node starts locked:
unlock it (logging in on the desktop does), then `imux mesh unlock`.

The keychain keeps the key from who copies the disk; `imux backup`
puts it in a file only your passphrase opens ([Backup](guide/backup.md)). A program
running as you can still ask an open keychain for it; a YubiKey that wants
a touch stops that too.

A server or a container often has no keychain. There the node does not
start without a YubiKey, unless systemd gives it the key: encrypted on the
disk, open in memory only while the service runs.

```sh
imux mesh key export node.key         # on a machine with a keychain
systemd-creds encrypt --name=imux-mesh-node node.key /etc/credstore.encrypted/imux-mesh-node
# in imux's unit, under [Service]:
#   LoadCredentialEncrypted=imux-mesh-node
```

A key an older imux left open in the state folder (`key`) is moved to the
keychain at the node's next start and read back; the file is then
`key.moved`, no longer read. Once the mesh runs, `imux state clean` deletes
it, and only if the keychain has that key.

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

## Rotating a node's key

`imux mesh key import` changes a node's peer ID, and every peer that
knew the old one has to be told by hand. `imux mesh key rotate` changes
it without that:

1. It makes a new key and a *handover*: both keys' public halves, the
   time, and each key's signature over both IDs. Before any peer hears of
   it, the new key is kept where the node's is: in the keychain, or sealed
   to the YubiKey in the state folder's `node.next` (with `--key FILE`, in
   `FILE.next`).
2. The session's node, still running on the old key, gives the handover
   to every peer in its configuration, and again to each one as it
   connects (`mesh.handover`).
3. The new key is put in place: in the file `--key` names, sealed to
   the YubiKey when one is set up, or in the keychain, as `key import`
   would. The node goes on with the old key until it restarts. If putting it in place fails
   (a PIN, a touch), the error gives the command that does it (`imux mesh
   key import`, with `FILE.next` for a key in a file), since the peers
   already follow that key.

![The key rotated: the old ID, the new one, and web1, which has taken it](img/rotate.svg)

A peer takes a handover only from the old key itself, and only while it
knows a peer by that key. It keeps the handover with its revocations (the
trust record, in the store and imux's own database) and from then on knows
that peer by the new key, under the same name, with the same role,
sessions, tags and limits. A handover never gives a peer more than it
had. The old key is let in beside the new one (named `NAME@` and the end
of its ID in `mesh.peers`) until the new one first connects, for a week
at most: the week over, the old key is let go at once.

Restart the node once its peers have the handover (`imux mesh stop;
imux mesh start`). A peer that never took it doesn't know the new key and
has to be invited again. A second `key rotate` is refused while a
handover is under way, by the node itself too (two run at once).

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

## Files from an older imux

The files `revoked`, `revocations`, `handovers`, `audit.log` and
`audit.log.1` in `$XDG_STATE_HOME/imux/mesh` are put in the database the
first time a node starts, read back, then renamed `.moved`: yours to
delete. One with a line that does not read is left as it is, and the node
stays off until it is mended, never taken for fewer revocations.

With the system keychain locked, the database does not open and the node
stays off, saying why. On a machine with no keychain there is no such
database: the records stay in those files.
