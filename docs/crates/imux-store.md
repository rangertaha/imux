# imux-store

`imux-store` is the session's history in a database: `imux store`. It
runs as a service of the session's kernel
([imux-kernel](imux-kernel.md)), hears the session's events, archives
what panes wrote, and keeps it all in SQLite, its tables SeaORM
entities. It answers the `store.*` and `perf.*` methods, and the
command line's `:output`. The mesh keeps its records here while a store
runs.

It is part of the one `imux` program (the `store` feature, on by
default); `cargo build -p imux --no-default-features` builds imux
without it, and `imux store` then says so. The crate also builds a
program of its own, `imux-store`, for its tests. Its only public item is
`cli::main(args)`, which `imux store` calls.

What the store keeps and why, for a person using it, is in [history:
imux store](../store.md#history-imux-store). This page is the
reference.

![What the store hears, keeps and answers](../diagrams/crate-imux-store-flow.svg)

## Running it

The store is off until it is switched on, like every one of imux's own
extensions:

```sh
imux store enable      # with every session from now
imux store start       # in this session only, until it ends
imux store status      # enabled or not; running, starting, failing or stopped
imux store logs        # what it wrote
imux store stop
imux store disable
```

These verbs are imux's, the same for each extension
([imux's own extensions](../services.md#imuxs-own-extensions)). Any
other words are the store's own: what a session runs, with these
options.

| option | default | what it sets |
|---|---|---|
| `-t`, `--target SESSION` | the one this runs in, else `0` | the session to join |
| `--db DB` | `$XDG_STATE_HOME/imux/store` | the database's folder |
| `--archive-mb N` | `200` | the archive's size cap, in megabytes; `0` is none |
| `--metrics-days N` | `7` | days of metrics samples kept; `0` keeps them for ever, here and in the four below |
| `--event-days N` | `30` | days of events kept |
| `--input-days N` | `30` | days of input history kept |
| `--chat-days N` | `30` | days of chat messages kept |
| `--perf-hours N` | `6` | hours of instrumentation spans kept |
| `--imux IMUX` | beside this one, else `imux` on the path (`$IMUX_BIN`) | the imux program |

The folder is made the user's alone (0700). With no state folder and no
`--db`, it refuses to start rather than use a shared folder.

One store has the database open at a time, by a lock file beside it
(`store.lock`). Another session's store says so once, then tries again
each half minute; nothing is kept for its session until then.

Asked to end (`SIGTERM`, as its session stops it), it writes what panes
wrote and it still held, forgets what this session's mesh node said of
its peers, and ends within half a second.

## What it hears

It joins as the service `store`, subscribed to these topics:

| topic | where it goes |
|---|---|
| `dag.*` | `event`; and `dag.run`, `dag.task` into the `dag_*` tables. A task running in a pane has that pane archived |
| `agent.*` | `event`; an agent's pane (`agent.spawned`) is archived |
| `fleet.*`, `client.*`, `pane.opened`, `pane.closed`, `pane.exited`, `pane.failed` | `event` |
| `usage.panes`, `operator.events`, `mesh.audit`, `mesh.event.*` | `event` |
| `metrics.sample` | `metric` |
| `input.history` | `typed`, an entry a row |
| `note.saved`, `note.deleted` | `note` |
| `chat.say`, `mesh.event.chat.say` | `chat`, each message once by its id |
| `fdc3.channels.saved` | `fdc3_channel` |
| `perf.spans` | `span`, `perf_node`, `perf_call` |
| `mesh.peer` | `mesh_peer` |

As it starts it also reads every note there is (one taken away while no
store ran goes), gives the session the context channels it keeps (the
session takes them in place of the config's, see [FDC3](../fdc3.md)),
publishes `store.ready` (so what keeps records in files while no store
runs, the mesh, moves them here), and registers the `output` command.

## The tables

One file, `store.sqlite3`, encrypted (SQLCipher; `src/key.rs` gets its
key from the system keychain, `Database::open` encrypts a plain one an
older imux left), written ahead (WAL), its free pages given back by
incremental vacuum. Each table is a SeaORM entity in
`src/entity.rs`; a store made before a column was added gets the column
added as it opens the file. Times a person reads are `at` (UTC, said as
RFC 3339). A value kept as `Json` reads as its text in `store.query`.

| table | key | what a row holds |
|---|---|---|
| `event` | `id` | an event of a topic kept: `session`, `topic`, `data`, `at` |
| `archive` | `seq` | a chunk of what a pane wrote, at most 8 KiB: `session`, `pane`, `title`, `text`, `lower` (the text lowercased, what a search tests), `at` |
| `dag_run` | `run` | a plan's run: `plan`, `state`, `began`, `ended` |
| `dag_task` | `run`, `task` | a task of a run: `command`, `node`, `state`, `pane`, `code`, `at` |
| `dag_need` | `run`, `task`, `need` | task `task` needs `need` done first |
| `dag_pipe` | `run`, `from_task`, `to_task` | one task pipes into another: `from_end`, `to_end` |
| `note` | `id` | a note, kept until it is taken away: `title`, `text`, `lower`, `at` |
| `fdc3_channel` | `place` | a context channel as the session last changed them: `id`, `name`, `colour` (`#rrggbb`), `description` |
| `typed` | `session`, `at_ms`, `entry` | an input history entry: `kind`, `text`, `lower`, `pane`, `status`, `took_ms`, `at`; a command's end fills in its row |
| `chat` | `id` | a chat message: `from`, `name`, `text`, `lower`, `me`, `to`, `agent`, `at` |
| `metric` | `id` | a metrics sample of a session: `session`, `sample`, `at` |
| `span` | `id` | an instrumentation span: `session`, `sid`, `parent`, `node`, `parent_node`, `path`, `detail`, `at_us`, `took_us`, `thread` |
| `perf_node` | `name` | a node of the architecture's graph: `seen` |
| `perf_call` | `from`, `to` | node `from` called node `to`: `count`, `took_us` in all, `seen` |
| `mesh_config` | `id` (`machine`) | what `mesh.toml` says, as JSON: `config`, `at` |
| `mesh_trust` | `id` (`machine`) | peers revoked here, revocation lists taken: `revoked`, `revocations`, `at`; only ever added to |
| `mesh_peer` | `session`, `peer` | a node's last word on a peer: `name`, `connected`, `addr`, `until`, `at_ms` |
| `mesh_door` | `session` | where a session's node takes the machine's shell commands: `path`, `peer`, `at` |
| `mesh_key` | `name` | a mesh key, sealed by the mesh: `kind`, `public`, `sealed`, `at`; the private half is never open here |

Beside each entity's own indexes, four are made for what is asked by
more than one column: `event_session_at`, `archive_session_seq`,
`metric_session_at` and `span_session_at`.

A chat message heard over the mesh is kept under its peer (its `id` and
`from` as `peer:…`), so a peer can neither write over another's message
nor speak as them.

### How long rows are kept

| table | kept for | set by |
|---|---|---|
| `event` | 30 days | `--event-days` |
| `metric` | 7 days | `--metrics-days` |
| `typed` | 30 days | `--input-days` |
| `chat` | 30 days | `--chat-days` |
| `span` | 6 hours | `--perf-hours` |
| `archive` | up to 200 MB, the oldest dropped first | `--archive-mb` |
| `note`, `fdc3_channel`, `dag_*`, `perf_*`, `mesh_*` | until changed or taken away | |

Old rows are taken away every 500 writes to a table, and at least once
an hour whether it was written or not. What is taken away is given back
on disk at most once an hour (`PRAGMA incremental_vacuum`). An archive
row is kept twice, as written and lowercased, so the archive takes
about twice `--archive-mb` on disk.

`mesh_peer` rows of a session are forgotten as its store starts and as
it ends: no peer is connected once it is gone.

### The archive

A watched pane's output is read through `imux stream`, as text by
[`plain::Plain`](imux-kernel.md#plain-terminal-output-as-text): escapes
let go, a line kept as it last looked. It is written a chunk at a time
(8 KiB a row at most), every two seconds or when a chunk's worth waits.
A line is never cut between two rows, unless it waited 30 s unended (a
prompt, a progress bar), grew past four chunks, or its pane closed. A
closed pane is kept three seconds for what it wrote still on its way.
Before a search, every whole line waiting is written first.

## Methods

A query a call asks is held to ten seconds: past it SQLite interrupts
it, and the caller gets an error rather than the store being held from
every other call. A `limit` is 50 when not given, and an error past
1000. The archive, the events and
the metrics are each session's: a call answers with this session's
unless it names another (`"session": "work"`).

| method | role | params | answers |
|---|---|---|---|
| `store.search` | viewer | `text`, `limit`, `session` | the newest archive chunks holding every word of `text` (its first 64), in any order, case ignored: each `{pane, title, at, lines}`, `lines` the chunk's eight lines with the most of the words |
| `store.typed` | operator | `text`, `kind`, `session`, `limit` | the input history, newest first, each text once: `{session, id, kind, text, pane, status, took_ms, at}`. Every session's unless one is named; `kind` as [`typed::kind`](imux-kernel.md#typed-and-kept) reads it |
| `store.notes` | viewer | `text`, `limit` | notes holding every word, newest saved first: `{id, title, text, at}` |
| `store.chat` | viewer | `text`, `limit` | chat messages holding every word, newest first: `{id, from, name, text, me, to, agent, at}` |
| `store.events` | viewer | `topic`, `session`, `limit` | events whose topic begins with `topic`, newest first: `{topic, data, at}` |
| `store.metrics` | viewer | `since` (default `1h`), `session`, `limit` | metrics samples of the last `since`, newest first: `fps`, `frames`, `draw_us`, `input_to_frame_us`, `bytes_in`, `bytes_out`, `messages`, `clients`, `rss_kb`, `cpu_ms`, `at` |
| `store.runs` | viewer | `limit` | plans' runs, newest begun first: `{run, plan, state, began, ended}` |
| `store.run` | viewer | `run` | a run's tasks by name: `{task, command, node, state, code, needs, pipes_to}` |
| `store.watch` | operator | `pane`, `title` (default `pane N`) | archives the pane's output from now on: `{pane}` |
| `store.query` | admin | `query`, `params` | one `SELECT` (or `WITH`), its `?` bound to `params` in order, run under `PRAGMA query_only`: at most 10,000 rows as JSON objects |
| `command.output` | viewer | `args` | `:output TEXT`: the first line of the five newest hits, one line |
| `perf.graph` | viewer | `since` (default `10m`), `session` | each node's calls and time, each edge's calls and total: `{nodes, edges, capped}` |
| `perf.hot` | viewer | `since` (default `10m`), `session`, `limit` | the slowest spans, slowest first, each with its path |
| `perf.compare` | viewer | `window` (default `10m`), `before` (default `1h`), `session`, `limit` | each node's median over the last `window` against the `window` ending `before` ago, the most changed first: `{node, before, after, p50_ratio}` |

A length of time (`since`, `window`, `before`) is `90s`, `10m`, `2h` or
`1d`; a number alone is seconds. `perf.*` reads at most the newest
100,000 spans of a window and says `"capped": true` when there were
more. What the spans are and how to turn them on is in
[performance](../performance.md#instrumentation-the-architecture-as-a-graph).

`store.query` refuses anything but one statement: a `;` between
statements, a NUL, `BEGIN` or a write are errors. The tables' columns
can be read the same way: `SELECT * FROM pragma_table_info('note')`.

```console
:output connection refused
$ imux call store.watch '{"pane":3,"title":"build"}'
$ imux call store.search '{"text":"watch AFTER"}'
$ imux call store.events '{"topic":"pane.opened"}'
$ imux call store.typed '{"text":"cargo","kind":"command"}'
$ imux call store.metrics '{"since":"1h"}'
$ imux call store.run '{"run":"release-1764…"}'
$ imux call store.query '{"query":"SELECT count(*) AS n FROM archive WHERE pane = ?","params":[3]}'
$ imux call perf.compare '{"window":"10m","before":"1h"}'
```

### The mesh's records

`store.mesh.*` keeps the records of [the mesh](../mesh-records.md#where-its-records-are-kept).
Reading what grants access takes an operator, changing it an admin (the
mesh's node is one). A change through `store.mesh.configure` or
`store.mesh.trusted` is published on `store.mesh.changed` (`{"what":
"config"}` or `{"what": "trust"}`), so the session's node reloads at
once, whoever made the change.

| method | role | params | what it does |
|---|---|---|---|
| `store.mesh.config` | operator | | `{config, at}`: `mesh.toml` as JSON, null when none is kept |
| `store.mesh.configure` | admin | `config` (an object) | keeps the configuration |
| `store.mesh.trust` | operator | | `{revoked, revocations}` |
| `store.mesh.trusted` | admin | `revoked`, `revocations` (lists of text) | adds to them, never replaces |
| `store.mesh.peers` | viewer | `session` | each node's peers: `{session, id, name, connected, addr, until, at_ms}` |
| `store.mesh.doors` | viewer | `id` | `{session, path, id}` of each door, or of one peer ID's |
| `store.mesh.door` | admin | `path`, `id`, `open`, `session` | a door kept (`open` not false) or taken away |
| `store.mesh.keys` | operator | | each key's `{name, kind, public, at}`, never its sealed half |
| `store.mesh.sealed` | admin | `name` | that key with its `sealed` half; `{"sealed": null}` when none |
| `store.mesh.seal` | admin | `name`, `kind`, `public`, `sealed` | keeps a key; one whose `sealed` does not begin `imux-sealed-` is refused |
| `store.mesh.forget_key` | admin | `name` | `{forgotten}`: whether one was there |

From the crate's tests:

```console
$ imux call store.mesh.trusted '{"revoked":["b"]}'
$ imux call store.mesh.door '{"path":"/run/imux/main.mesh","id":"12D3KooWme","open":true}'
$ imux call store.mesh.doors '{"id":"12D3KooWme"}'
```

How private keys are sealed before they come here is in
[the mesh](../mesh-service.md#mesh-imux-mesh).

## Inside

| file | what it holds |
|---|---|
| `cli.rs` | the program: options, the topics kept, the loop that serves calls, keeps events and archives |
| `database.rs` | the one way to the database: one connection on one task. A write is queued and nobody waits on it (at most 4096 queued); a query waits only for what was queued before it, so it reads every write made before it was asked |
| `entity.rs` | the tables, a SeaORM module each |
| `pane.rs` | a watched pane's text on its way to the archive |
| `perf.rs` | spans kept, and `perf.*` |
| `mesh.rs` | the mesh's records, and `store.mesh.*` |

The tests in `tests/e2e.rs` start a session with the store, watch a
pane, search its output, refuse writes through `store.query`, and check
that the channels a session changed are the next session's.
