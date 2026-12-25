# The fleet's PKI: design

Status: built, steps 1 to 5 of the build order below; keys on a
YubiKey are tested against SoftHSM in CI, and were tried on a real
YubiKey 5C. Today each node lists the peers it allows
in `mesh.toml`, by peer ID ([the mesh](mesh.md)). That stays, for
development and small fleets. For hundreds of nodes and many people it
does not scale, and a node's key is a file that can be copied. The PKI
replaces the lists with certificates from a fleet CA whose key never
leaves a YubiKey, and gives people keys of their own on YubiKeys too.

## Decisions

The plan left four questions for the owner. The owner asked for the best
recommendations instead, so they are made here; each can be changed, and
a change is a change to this document first.

| Question | Decision | Why |
|---|---|---|
| PIV or FIDO2 for people | **PIV** (slot 9a, signing with touch) | PIV signs any data, through PKCS#11 (`libykcs11`), the same way for people and the CA; FIDO2 signs only WebAuthn or SSH-shaped challenges and needs its own protocol. |
| An offline root and an intermediate | **Yes**: a root on a YubiKey kept offline signs the fleet CA (another YubiKey, slot 9c) | The fleet CA can be replaced, its certificates revoked, without re-enrolling every node by hand. |
| Key type | **P-256 (ECDSA)**, on YubiKeys (which every firmware has) and in software keys (development, CI) alike; nodes' own libp2p keys are Ed25519 | Ed25519 on a YubiKey needs firmware 5.7. Verification takes both. |
| How roles map to permissions | A certificate carries the role and its limits (tags of nodes, `sessions`, `open`, `publish`); a node takes them, capped by its own `ca.most` | One place says what a person may do; each node can still say less. |

## What a certificate is

imux's own, Protobuf-encoded (as the mesh's wire), signed by its issuer:
not X.509, so that verifying it is a page of code, not an ASN.1 parser.

```text
Cert {
  kind         root | ca | node | user | session
  serial       16 random bytes
  name         "web1", "alice"
  key          the subject's public key (node, session: its libp2p key)
  role         none | viewer | operator | admin
  tags         nodes it applies to (["web"]: nodes tagged web); empty: all
  sessions, open, publish            as in mesh.toml
  not_before, not_after               seconds since the epoch
  issuer       the issuer's key, by its hash
}
signature by the issuer's key
```

- **root** signs **ca**. A **ca** signs **node** and **user**
  certificates.
- A **user** certificate binds a person's PIV key to their name and role.
- A **session** certificate is signed by the user's key (touch on their
  YubiKey). It binds the libp2p key of the node or command they use, for
  eight hours by default. That way a person's rights travel with them,
  not with their laptop's node key.
- A **node** certificate binds a node's libp2p key: its name, its tags
  and the role it has on other nodes (usually `none` or `viewer`).
- A node whose own key is on a YubiKey signs a **session** certificate
  too, a day at a time, for the key it runs with
  ([below](#a-node-s-own-key-on-a-yubikey)). It never gives more than the
  node's own certificate.

A chain is presented, leaf first: `[session, user, ca]`,
`[session, node, ca]` or `[node, ca]`.
A node holds the root's public key and checks each chain up to it:

- every signature;
- the time window;
- each certificate's kind against its issuer's;
- the leaf's key matching the peer's libp2p key (proved by the Noise
  or TLS handshake);
- no serial or key revoked;
- the node's tags among the certificate's.

## Admission

With `ca` set in mesh.toml:

```toml
[ca]
root = "ecdsa:BASE64…"    # or ed25519:…; the root's public key
most = "operator"         # the most any certificate gets here
```

(`tags`: this node's own; `chain`: its own chain, presented to the
peers it calls; `wait`: seconds a stranger has, default 10), a peer not
on the allow list may connect. Then:

- It must present a chain (a `mesh.cert` call on the call protocol)
  within 10 s, or its connection is closed.
- Until a chain checks out, the guard has no entry for it, so its calls
  are refused.
- A chain that checks out gives the peer the certificate's role (at most
  `most`), its limits and a rate. The peer is named in the audit log by
  certificate name and serial.

This loosens T1 (deny by default) for the handshake only: strangers can
finish one, then are dropped. Meanwhile the node tells them nothing and
gives them nothing: every protocol but calls (Kademlia, gossip events
and the topics it subscribes to, identify, relaying, hole punching) is
held shut on a stranger's connection, nothing read from it and nothing
sent, until its chain checks out (or mesh.toml, reloaded, names it);
then all of it goes on, on the connection it has. A stranger is never
put in the routing table, so no other peer's lookup is given it. Its
calls are refused by the guard, `mesh.cert` alone taken. Taking `[ca]`
away by `mesh.reload` waits for a restart, as the answer says: until
then strangers may still connect, and are still told nothing.

A peer's addresses in the routing table are the ones it told last (at
most 16): first those it is connected from, then those held already
that it still tells, then public before private before loopback and
link-local, so a peer of many interfaces keeps the one it is reached
at. A peer revoked, expired or taken out of mesh.toml (a peer, a
bootstrap node or a relay) is taken out of it, never handed to a
lookup again. A node that listens where strangers can reach it should also use
`pnet`.

## Revocation, expiry, renewal

- **Revocation** (T5): the fleet CA signs a revocation list (serials and
  keys). It is gossiped on the mesh's `revocations` topic, taken only
  when the CA signed it, and kept as a file each node loads at start.
  `mesh.revoke` (gossiped on `revoke`) stays for peers on allow lists.
- **Expiry**: node certificates last 90 days, user certificates a year,
  session certificates 8 hours.
  - A node certificate is renewed by signing it again (`imux mesh ca
    sign node`, a touch on the CA's YubiKey) and `mesh.reload`, or on
    its own when it was enrolled (below).
  - `imux mesh login` makes a new session certificate (a touch on the
    person's).

## Enrollment

Signing each server's certificate by hand does not scale: every one is
a touch on the CA's YubiKey, again every 90 days. A fleet instead runs
an issuing CA on one locked-down machine, which enrolls servers by
one-time codes and renews their certificates as they come due.

The issuing CA is signed by the root on its YubiKey, plugged in for
that one touch, then put away; the issuing CA's key stays a file in the
folder `--dir` names (without `--dir`, in the system's keychain, where
the machine has one):

```sh
imux mesh ca init --dir /srv/issuing --issuing \
    --pkcs11 /usr/lib/x86_64-linux-gnu/opensc-pkcs11.so --root-slot 9c   # 30 days
```

A root kept as a file (the first `ca init --dir FOLDER` without a token
leaves it as `root.key` in that folder; without `--dir` it is in the
system's keychain) is named with `--root-key`:

```sh
imux mesh ca init --dir /srv/issuing --issuing --root-key /media/offline/ca/root.key
```

An issuing CA is never made without one of the two: a root made for it
would be one no node trusts.

The node of a session on that machine issues with it, `issue` naming
its folder:

```toml
[ca]
root = "ecdsa:BASE64…"
most = "operator"
tags = ["web", "db"]          # the nodes' tags it takes
chain = "/srv/hub.chain"      # its own node certificate
issue = "/srv/issuing"        # ca.key and ca.cert, from ca init
```

```sh
# on the issuing machine: a code for web-1 … web-20, each working once,
# within the hour (--hours, up to 24)
imux mesh admit web --count 20 --tags web --role operator

# on each server (cloud-init, Ansible): no USB, no CA key
imux mesh join imux-enroll-1:…
```

- `imux mesh ca enroll` and `imux mesh enroll CODE` are the same two
  commands by their older names.
- A code holds the issuer's peer ID and addresses, the network's
  bootstrap nodes and relays, the root's public key and a throwaway key's seed. The issuer keeps what the
  certificate holds (name, tags, role): a code says none of it, and
  works for one enrollment within its hours.
- `imux mesh join CODE` connects as the throwaway key and sends the
  server's own peer ID and public key, signed with its key over both
  IDs and the throwaway key's. The issuer signs a node certificate for
  it (90 days) and sends its chain back.
  A node certificate never outlasts the CA that signed it: one issued
  in the CA's last days ends with it.
- The server joins with it (`mesh.join`): the root, its chain, the
  issuer (`[ca] issuer`, its peer ID) and the issuer as a bootstrap
  node. It shows the issuer its chain as they connect, so the issuer
  can call it at once, by its certificate's name.
- **Renewal**: with a third of its chain's time left (counted to
  when the chain ends: the CA's end, when that is sooner), a node asks
  its issuer (`mesh.renew`, at most once an hour). The issuer signs the
  same certificate again, the same name, tags, role, sessions and
  programs and the same serial (so revoking it revokes every renewal),
  for 90 days from then and no longer than its own CA lasts, when the
  chain is the node's own, holds, is due, is revoked nowhere and was
  signed by an issuing CA. An issuer whose CA ends no later than the
  chain does refuses, and the node asks again an hour later: the next
  CA is not made yet.
  The node keeps it in its chain's file and shows it from then on.
- **The issuing CA lost or taken**: revoke its certificate with the
  fleet's CA (`imux mesh ca revoke`), make a new one, and the servers
  enroll again. The fleet keeps trusting the root. An issuing CA itself
  revokes nothing, and signs nothing by hand (`ca sign`, `ca revoke`
  refuse its folder): its key is a file on a machine online, and nodes
  take no revocation list it signs.
- **Its own certificate** lasts 30 days (`--days` to change): made
  again by `ca init --issuing` in a new folder with the root's YubiKey
  well before it ends (a third of its time left at the latest, so the
  nodes it signed renew from the next one before it lapses), and
  `issue` pointed there. The servers renew from the new one: an issuer
  renews a chain any issuing CA under the root signed (named `issuing`
  in its certificate), not revoked, never one the fleet's own CA signed
  by hand.
- **Revocation lists** stay in force: a list is checked against when it
  was signed, so what it revoked stays revoked after the CA that signed
  it ends.

## Commands

```sh
IMUX_PKCS11_PIN=… imux mesh ca init --pkcs11 /usr/lib/libykcs11.so --slot 9c   # the CA's key, on the YubiKey
imux mesh ca sign node web1 --key 12D3KooW… --tags web --days 90 > web1.cert
imux mesh ca sign user alice --key ecdsa:… --role operator --tags web
imux mesh login --user-key alice.key --user-chain alice.chain   # 8 h
                                          # (on a YubiKey: --pkcs11 … --slot 9a)
imux mesh cert show web1.cert
imux mesh ca revoke SERIAL                # into the signed list, gossiped
imux mesh admit web --count 20 --tags web       # one-time codes, from the issuing node
imux mesh join imux-enroll-1:…            # on the server
```

Without `--pkcs11`, keys are software keys in files (mode 0600), for
development and CI.

A person's identity can travel on the YubiKey alone, its key made there
and its chain kept in the same slot, so `login` needs no files:

```sh
imux mesh key new --yubikey --slot 9a --name alice     # made on the key; prints its public key
imux mesh ca sign user alice --key ecdsa:… > alice.chain
imux mesh key chain put alice.chain --slot 9a          # kept in 9a's certificate
imux mesh login --pkcs11 /usr/lib/x86_64-linux-gnu/opensc-pkcs11.so --slot 9a
imux mesh key slots                                    # what each slot holds
```

`key new --yubikey` asks for the PIN and touch policies
(`--pin-policy never|once|always`, `--touch-policy never|always|cached`;
once and always unless said), and leaves a slot that holds a key alone
unless `--force` is given. It and `key chain put` talk to the YubiKey
itself over PC/SC, as PKCS#11 cannot set a YubiKey's policies: they need
imux built with the `piv` feature (the macOS and Windows releases are;
on Linux `cargo install imux --features piv`, with `libpcsclite-dev`),
the YubiKey's management key (the factory one, or `IMUX_PIV_MGM` as hex)
and its PIN. The slot's certificate is X.509, self-signed by the slot's
key, so `ykman`, OpenSSL and other PIV tools read it as any other; the
chain is in its Netscape Comment extension, after `imux-chain-1`.
Reading it back (`login`, `key chain show --pkcs11 …`) goes through
PKCS#11 and needs no PIN.

![imux: pki, recorded](casts/pki.svg)

## On a real YubiKey

Tried on a YubiKey 5C (firmware 5.2.4) with Yubico's `libykcs11.so`:
`ca init` with the CA in 9c, signing a person and a node, a person's key
and chain in 9a, `login`, revocation, and a node's own key in 9e.

- **Touch.** A key with touch policy `ALWAYS` or `CACHED` blinks and
  waits about 15 seconds for each signature. imux says so before it
  signs. When no touch comes, it asks again, three times in all, then
  says no touch came. Over PKCS#11 a missed touch comes back as
  `CKR_USER_NOT_LOGGED_IN`, and imux logs in again before the next try.
- **`key new --force`.** The slot's old certificate is removed before
  the new key is made. If the new key's own certificate isn't written
  (no touch), the slot holds a key with no certificate, never one under
  the old key's name and chain. Run the command again to finish it.
- **The PIN** is the PIV PIN (`IMUX_PKCS11_PIN`, else asked), the same
  for both modules. With firmware before 5.3, nothing can tell whether
  it is still the factory one.
- **Modules.** `libykcs11.so` (Debian: `ykcs11`) and OpenSC's
  `opensc-pkcs11.so` both work; key IDs 1–4 are slots 9a, 9c, 9d, 9e in
  both.
- **pcscd 2.5** runs as its own user. It needs libccid 1.8 or later,
  whose udev rule hands the reader to the `pcscd` group, and the YubiKey
  plugged in again after the upgrade. Until then it finds no reader
  (`LIBUSB_ERROR_ACCESS` in its log) and imux says no YubiKey was found.

## A node's own key on a YubiKey

A node's key can be copied off its machine by a program running as you
(T5): the keychain gives it to any that asks. With `imux mesh key
token`, the key stays on a YubiKey instead. libp2p signs
with the key it runs with on every connection and every gossiped
message, which a YubiKey could not keep up with. So the key on the
YubiKey is the node's identity, and the node runs with another:

- At each start, the node makes a key in memory. Its key on the YubiKey
  signs a **session** certificate for that key, for a day. That takes
  the PIN and a touch (`imux mesh unlock`).
- It presents `[session, node, ca]`. A peer under `[ca]` checks it as
  any other chain; the session gets the node's name, tags and limits,
  and never more than the node's role.
- With a third of the day left (8 hours), the node asks for a touch (a
  notice) and signs a new session for the same key. Untouched, it asks
  again every 10 minutes, and its peers refuse it once the day is out.
- Nothing usable is ever on disk. A key read out of memory is good until
  its session runs out; revoking the node's certificate ends every
  session it signed.

```sh
ykman piv keys generate --touch-policy CACHED --pin-policy ONCE 9e 9e.pub
imux mesh key token --pkcs11 /usr/lib/libykcs11.so      # slot 9e unless --slot; prints its key
imux mesh ca sign node db1 --key ecdsa:… > db1.chain    # [ca] chain = "db1.chain"
imux mesh unlock                                        # the PIN, a touch: the node starts
imux mesh key token --off                               # back to a key in the state folder
```

Touch policy `CACHED` asks a touch at start and at each renewal. A node
nobody is near therefore stops a day after its last touch; that's the
point of keeping its key on a YubiKey. The node's peer ID changes at
each start, so it joins by certificate (`[ca]`). Peers that list it by
ID in `mesh.toml`, invitations, and `imux mesh join CODE` don't apply.
Shell commands such as `imux forward` and `imux cp` go through the
session's node as before.

## Build order

1. The certificate format, signing and checking with software keys;
   `ca init`, `ca sign`, `cert show`. Tests: forged, expired, wrong kind,
   wrong key, wrong issuer. **Built**: software keys are P-256 (as
   on a YubiKey) for the root and the CA, kept in the CA's folder (mode
   0600); a node's key may be given as its peer ID (an Ed25519 one holds
   the key).
2. Admission by certificate: the `cert` protocol, the guard built from
   chains, the audit naming certificates. **Built**: chains travel as
   `mesh.cert` on the call protocol, a node presenting its own before its
   first call to a peer (and taking the peer's back, both ways); a peer
   that checks out is added to the node's peers under its certificate's
   name (`alice@xxxxxx` when the name is taken by another key) until its
   certificate ends; the allow list is off with `[ca]`, a peer not proven
   within `wait` seconds closed. A peer mesh.toml lists too is held to
   the narrower of the two from the call it presents for on (its
   connection kept). Tests with a hostile peer:
   - no chain, or a chain for another key;
   - an expired chain, or a revoked one;
   - a session certificate past its user's.
3. People: user and session certificates, `login`. **Built**:
   `imux mesh key new FILE` makes a person's key (P-256) and prints it
   for `ca sign user`; `imux mesh login --user-key … --user-chain …`
   signs a session certificate for this machine's mesh key (8 hours by
   default, the role asked for never more than the person's) and writes
   the chain `[ca] chain` names; `mesh.reload` presents it afresh.
4. YubiKeys over PKCS#11 (`cryptoki`): P-256 signing with touch. Tested
   in CI against SoftHSM (no YubiKey there), by hand against a YubiKey.
   **Built**: `--pkcs11 MODULE --slot SLOT` (the PIN in
   `IMUX_PKCS11_PIN`) on `ca init` (`--root-slot` for the root too),
   `ca sign`, `ca revoke`, `key show` and `login`: the token signs
   (ECDSA over SHA-256, its `r‖s` made DER, as libp2p checks), the key
   never leaves it. A slot is a PIV slot as `libykcs11` numbers them
   (`9a` 1, `9c` 2, `9d` 3, `9e` 4) or `id:HEX` for any token. CI makes a
   SoftHSM token and signs a CA's certificates and revocation list on
   it; with a YubiKey, the module is `libykcs11.so`. Keys made on the
   YubiKey with its policies and chains kept in its slots (`key new
   --yubikey`, `key chain put|show`, `key slots`, `login` with no
   `--user-chain`) are built on PC/SC (the `piv` feature); CI reads a
   chain from a SoftHSM slot's certificate for `login`, and the rest is
   tried by hand on a YubiKey.
5. The CA's signed revocation list, gossiped and kept; renewal.
   **Built** (renewal is signing again): `imux mesh ca revoke SERIAL|ID…`
   signs the CA's list again; `mesh.revocations {text}` gives it to a
   node, which takes it when it checks out up to its root and is newer
   than the one it holds, keeps it (in imux store's database, else `revocations` in its state folder,
   and `[ca] revocations` names one to start with), closes every admitted
   peer whose key or any certificate of whose chain it names (a person
   revoked takes their sessions with them), and gossips it on
   `revocations`, which every node takes from any peer: the CA's
   signature is what counts. A peer it closes stays barred for as long
   as the node runs, whatever lets it in otherwise (mesh.toml's entry,
   a bootstrap node's or relay's line, a reload, a chain presented
   anew); one revoked by key stays barred across restarts too (the list
   is kept), one revoked by a certificate's serial until the node
   restarts (it knows the key by the chain it presented: revoke the key
   too, `ca revoke ID`, to bar it for good).
