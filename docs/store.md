(history-imux-store)=
# History and search: imux store and imux search

`imux store` (`crates/imux-store`) keeps a session's history in SQLite
(one file, `$XDG_STATE_HOME/imux/store/store.sqlite3`, its tables SeaORM
entities): every event
of plans, agents, the fleet, panes and clients (the history and audit
log, a month of it: `--event-days 30`), each `imux dag` run as a graph (its tasks, the
tasks each needs and pipes to, each task's state and exit code), and an archive of what panes
wrote, searchable: every plan task's and agent's pane, any pane asked for
(`store.watch`), within a size cap (`--archive-mb 200`), the oldest
dropped first; the session's metrics samples, a week of them
(`--metrics-days 7`); and as events, how panes, keys and commands are
used (`usage.panes`), panes failing (`pane.failed`) and the person's own
actions (`operator.events`: keys, the mouse, the menu, the command line,
never what is typed into a program; see [the operator](guide/ranking.md#the-operator-what-you-do-learned));
and the input history (`input.history`: what the person typed and
pasted, the commands their shells ran, their snippets; a month of it,
`--input-days 30`, searched with `store.typed` across sessions (one
store holds the database at a time: another session's waits for it); see
[input history](guide/input-history.md#input-history-what-you-typed-and-pasted)).
The person's notes are kept too (all of them read when it starts, then
`note.saved`: their title and text, for
good, until a note is taken away), searched with `store.notes`; and
the chat's messages (`chat.say`, here and over the mesh, each kept once
by its id; a month of them, `--chat-days 30`), searched with
`store.chat`. The context channels a session added, edited or deleted
are kept as well (`fdc3.channels.saved`) and given to each session as
its store starts, in place of the config's ([FDC3](fdc3.md)).
The input history holds what was typed at a password prompt too: the
database is the person's alone (`0700`) and encrypted, and
`input-history off` in the config keeps nothing.

(the-database-is-encrypted)=
## The database is encrypted

The whole file is encrypted (SQLCipher, AES-256), its write-ahead log
with it. The key is 32 random bytes, made with the database and kept in
the system keychain (GNOME Keyring, KWallet or KeePassXC; Keychain on
macOS; Credential Manager on Windows) as `store/ID`, the ID written in
`key.id` beside the database. A copy of the file, a backup or a disk
taken out, opens for nobody without that key; a program running as you,
with the keychain unlocked, can ask for it as imux does.

- **Lose the key and the history is lost.** Nothing else opens it: the
  store says so and leaves the file as it is. `imux backup` takes the key
  too ([Backup](guide/backup.md)).
- **No keychain** (most servers and containers): the store does not
  start, unless systemd gives the key
  (`LoadCredentialEncrypted=imux-store`, 32 random bytes).
- **From an older imux**, the plain database is encrypted as the store
  first starts, each table's rows counted, and the old one kept beside it
  as `store.sqlite3.plain`. It is still readable: delete it once you have
  seen your history is there.

![Events flow into the store; finders, search and MCP read it](diagrams/store-flow.svg)

```sh
imux store enable      # with every session from now (imux store start: this one)
```

```console
:output connection refused                  # where it was seen, on the command line
$ imux call store.search '{"text":"FAIL parser"}'  # chunks with every word, newest first
$ imux call store.runs                      # the plans run, newest first
$ imux call store.run '{"run":"release-1764…"}'   # a run's tasks, needs, pipes, states
$ imux call store.events '{"topic":"agent."}'     # what agents did
$ imux call store.typed '{"text":"cargo","kind":"command"}'  # commands run, every session
$ imux call store.notes '{"text":"nginx"}'  # notes holding every word
$ imux call store.chat '{"text":"deploy"}'  # chat messages holding every word
$ imux call store.metrics '{"since":"6h"}'       # the session's metrics over time
$ imux call store.query '{"query":"SELECT run, task FROM dag_task WHERE code != ?","params":[0]}'
$ imux call store.mesh.config               # the mesh's configuration (store.mesh.*: the mesh's records)
```

The archive, the events and the metrics are each session's: a call
answers with this session's, or another's when it names one
(`{"session":"work"}`), a pane's number being its session's own. A
session renamed takes them with it. The
input history (`store.typed`) is every session's unless one is named,
and an operator's to read back (a viewer's call is refused), as
`input.history` is: it holds passwords typed at a prompt too.

A search finds the chunks holding every word of it (its first 64
words), in any order, and shows the lines with the most of them. Output is archived a line at a
time: a chunk ends at a line's end, and an escape sequence or a
character cut between two reads is put back together.

What is dropped (the archive past its cap, rows past their days) is
freed on disk too: the database gives its free pages back when the store
starts and then at most once an hour after rows were taken away
(SQLite's incremental vacuum), so its file holds about what is kept. An
archive row is kept twice, as written and lowercased (what a search
tests, case ignored in every script), so the archive takes about twice
`--archive-mb` on disk. A call (`store.*`, `perf.*`, `store.query`
too) is stopped after ten seconds with an error (SQLite interrupts it),
rather than holding the store, and every other call, while it runs; `perf.*` reads at most
the newest 100,000 spans of its window (`perf.graph` says `"capped":
true` when there were more).

`store.query` (SQL, SQLite's, its `?` bound to `params` in order) needs
an admin, and only reads: it takes one `SELECT` (or `WITH`), read as
a table, under `PRAGMA query_only`, so it can change nothing, and
answers with its first 10,000 rows. A table's columns are read the
same way: `SELECT * FROM pragma_table_info('note')`. The tables are `event`, `archive`, `dag_run`,
`dag_task`, `dag_need`, `dag_pipe`, `note`, `typed`, `chat`, `metric`,
`span`, `perf_node`, `perf_call` and `mesh_*`; a value kept as JSON
reads as its text. `cargo build -p imux --no-default-features` builds
imux without the store, where `imux store` says so and the mesh keeps
its records in files.

The store began on SurrealDB (in `$XDG_STATE_HOME/imux/db`): that
folder is no longer read, and can be deleted.

# Search by meaning: imux search

`imux search` (`crates/imux-search`) finds what panes show by meaning,
not only by their words: "the build failed with a type error" finds
`error[E0308]: mismatched types`, "web server requests" finds an access
log. Each pane's screen and scrollback is cut into chunks where their
content says (so a chunk stays the same as the scrollback moves), each
kept in memory only, never written down, as its hash, its embedding,
its words hashed and its lines as last read (what a hit shows). A search ranks the chunks
twice, by meaning and by the words (BM25), and fuses the two by
reciprocal rank: the very words come up even where the model ranks them
low, and a chunk with none of them must be near in meaning to be found
at all. Each hit says its `score`, whether it holds the `words`, and how
`near` it is, with its lines as the pane shows them now. A query is
read up to its first 4 KB and 64 distinct words; past them, each hit
says `"query_cut": true` (and `:like` says so). Output gone from a pane's scrollback, or a pane closed,
is gone from the index. A pane whose program has the alternate screen
(vim, less, htop) keeps its scrollback in the index, and what that
screen shows is found too while it shows it (`pane.read` says
`"alternate": true`). Only panes that wrote since are read again, every
three seconds.

Embeddings come from a small Model2Vec model run on the CPU
(`minishlab/potion-base-8M` by default, fetched once into the Hugging
Face cache; `--model DIR` for a local copy). `--model hash` needs no
model: hashed words, lexical and offline. No output leaves the machine.

```sh
imux search enable      # with every session from now (imux search start: this one)
```

```console
:like the database is down                        # on the command line
$ imux call search.semantic '{"text":"disk full","limit":5}'
$ imux call search.status                         # model, panes, chunks
```
