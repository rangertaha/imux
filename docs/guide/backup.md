# Backup and restore

What imux keeps on this machine, written to one file sealed with a passphrase, and put back here or on another machine.

```console
$ imux backup ~/imux.age               # asks for a passphrase, twice
$ imux restore ~/imux.age --list       # what is in it; changes nothing
$ imux restore ~/imux.age              # put back, where imux keeps nothing yet
$ imux restore ~/imux.age --replace    # what is here is set aside first
```

![A backup made, its passphrase asked for twice, then what is in it listed](../img/backup.svg)

imux keeps its keys in the system keychain, not in files, so a copy of
`~/.local/state/imux` alone cannot be opened elsewhere: the history stays
encrypted, and the mesh has no node key. A backup has the keys in it.

## What is in it

| | |
|---|---|
| Layouts, notes, the mesh's chains, revocations and audit log, your name in the chat, the agents' and plan runs' records | imux's own database |
| Extensions' files | the folder `$XDG_DATA_HOME/imux` |
| Settings | the folder `$XDG_CONFIG_HOME/imux`, `mesh.toml` too |
| History | the store's database, copied as of one moment while sessions run |
| Mesh | the node's configuration |
| Keys | the database's, the node's, your networks' and your CAs' |

Not in it: agents' worktrees (commit and push those), what `imux cloud`
downloaded (it is downloaded again), old key files set aside as `NAME.moved`, and a key systemd gives the service. A key sealed
to a YubiKey is there sealed: a restore needs the same YubiKey. A key the
keychain has lost is listed as `MISSING`.

## The passphrase

At least 12 characters; four or five words do well. **Without it nobody
can open the file, you included.** Keep it somewhere other than this
machine. Typed in a pane, it goes into the input history like all typing
(which is encrypted); type it in a terminal outside imux to keep it out.

A script gives it on stdin:

```sh
secret-tool lookup backup imux | imux backup "$HOME/imux-$(date +%F).age" --passphrase-stdin
```

The file is an [age](https://age-encryption.org) file with a tar in it, so
it opens without imux too. Unpacked, `secrets.json` holds your keys in the
open: delete it when done.

```sh
age -d ~/imux.age | tar -tv
```

## Restoring

End every session first (`imux kill --keep -t NAME`); a running one would
write over what is restored, so imux refuses. The whole file is read and
checked before anything changes: with a wrong passphrase or a damaged file,
all stays as it was. One cut short while it changes things (a kill, a
power cut) is undone by the next `imux` command you run, which says so:
restore again then.

- Where imux keeps something already, it stops and says what. `--replace`
  sets those files aside in a folder `.before-restore-TIME` inside each of
  imux's folders. A different key of the same name in the keychain is kept
  as `replaced/TIME/NAME`.
- `--keep-config` leaves the config folder here as it is.
- The machine needs a system keychain when the backup has keys in it.
- **One node, one machine.** A restored node key makes this machine the
  mesh node the backup was made on. To move, restore and stop using the old
  one; for a second machine, restore nothing of the mesh and
  [invite it](../mesh-service.md).
