# The kernel and imux's own services

## Kernel and services

A session runs a small kernel (`crates/imux-kernel`) that owns no
feature: it routes messages between the session and its services.
Services subscribe to topics and publish events, provide methods and
call each other's; a method no service provides is the session's own. A
service runs in imux's process or in a process of its own, the same
messages either way; one in imux's process that fails is caught and
started again, waiting longer each time.

The session publishes events (`pane.opened`, `pane.closed`,
`pane.exited`, `pane.failed`, `notice.posted`, …; each only made when
someone listens) and answers methods (`pane.list`, `pane.read`,
`pane.type`, `command.run`, `note.*`, `chat.*`, …). `imux api` lists them
all, each with its role, parameters and result, as the table in
[extending.md](extending.md) does.

```console
$ imux services                              # the kernel's services
$ imux call pane.read '{"pane":2}'           # any method, JSON in and out
$ imux service watcher                       # join as a service: JSON lines on stdin/stdout
{"subscribe":{"topics":["pane.*"]}}
{"provide":{"methods":["greet"]}}
```

A service in another language joins the same way, or over the socket: a
`{"Service":{"name":"…"}}` frame, then a JSON object a line each way
(`welcome`, `event`, `call`, `reply` from the kernel; `subscribe`,
`unsubscribe`, `provide`, `publish`, `call`, `reply` to it). The config's
`exec-service NAME CMD…` lines keep such programs running (`$IMUX` names
the socket): one that ends is started again after a wait.

## imux's own extensions

The mesh, store, fleet, DAG, agents and search are part of the `imux`
program, each off until it is switched on:

```console
$ imux mesh enable          # with every session from now, and this one at once
$ imux mesh disable         # with none, stopped here
$ imux mesh start           # in this session only, until it ends (-t SESSION: that one)
$ imux mesh stop
$ imux mesh status          # enabled or not; running, starting, failing or stopped here
$ imux mesh logs            # what it wrote
```

With no `-t`, `enable`, `disable`, `start`, `stop`, `status` and `logs`
(and `imux ext`'s) act in the session they run in, else the only
session running; with several running and none named they say which,
and take none (`imux ext list` then lists the manifests, no session's
state).

A session runs its extensions with the very `imux` binary it runs
(`/proc/self/exe` on Linux): one started after `imux` is upgraded under
a running session is still the session's own build. One stopped (`stop`,
`disable`, its manifest changed, the session ending, or renamed when it
does not subscribe to `session.renamed`) is asked
to end first (`SIGTERM`, to its whole process group) and given two
seconds, then stopped whole (two seconds for all of the group, not its
first program alone: a wrapper script that ends at once leaves what it
started its grace): the store writes what panes wrote and it
still held, the mesh says goodbye. The session never waits on it; one
of the same name starts again only once it is gone. A manifest's
`description` changed restarts nothing.

Each one's output goes to `SESSION+NAME.log` beside the session's
socket; past 4 MiB, when it starts or while it runs, that log is moved
to `SESSION+NAME.log.1` (one there before goes; while it runs, copied
there and emptied, the extension writing on into it). `logs` prints both, as
written. They move with the session when it is renamed, and go when it
is ended on purpose (killed without `--keep`, quit, its last pane
closed) or started afresh.

A Rune plugin's service and an extension never share a name: at a
session's start a plugin's service named as an extension is left out,
and so is one providing a method in an extension's namespace (`mesh.`,
`store.`, another plugin's service's) or the session's (`pane.`); a
manifest written later with a plugin's service's name is left out when
the config is read again; all said. A plugin's service is an operator:
it publishes none of the session's topics (`mesh.event.*` included) and
replaces none of its methods ([scripting](rune.md)).

Any other words are its own (`imux mesh run b -- uptime`, `imux dag
plan.toml`; `imux mesh --help`). `enable` writes
`~/.config/imux/extensions/mesh.toml` with `autostart = true`: a
manifest's `command`, `role` and `description` may still be set there,
and without them it is imux's own. `imux ext list` shows them with the rest.

In a session, `:services` (or SESSION → Services in the menu) lists them,
imux's own first: each row a chip of its state (running green, starting
amber, failing and stopped red), its name, and a status bar (its role,
enabled or not, how long it has run, its messages a minute; while it
waits to start again, how many times it ended in a row, when it starts
next and how it last ended). One that has ended twice in a row or more,
and not run steadily (30 s) since, is failing; `imux NAME status` and
`imux ext list` say so too. Enter starts the one
picked in this session, or stops it. Beside the list, its preview:

- its process: pid, uptime, restarts, CPU time, memory, threads, log size;
- what the kernel measured of it: messages and bytes received and sent,
  messages a minute and when it last sent anything, the events it heard
  and published, the calls it made, the calls it served (errors,
  timeouts) and how long it took to answer them (average, most, last);
- its role, command, and the end of its log.

The list stays as the services are: one starting is seen running once
its process is up and it has joined the kernel; one up that never
joins stays starting.

<div class="cast" data-src="casts/services.cast"></div>

The kernel measures every service alike, where its messages pass: no
service counts itself. `imux services` and `kernel.services` give the
same measurements, each service's `meter`.

## DAG orchestration: imux dag

![imux dag running a pipeline, a pane a task](img/dag.svg)

`imux dag` (`crates/imux-dag`) runs a DAG of tasks in a session, each in a
pane of its own once the tasks it needs have succeeded: a program outside
imux, a service of its kernel. A plan is TOML:

```toml
[settings]
parallel = 4            # tasks at once
on_failure = "stop"     # or "continue": what does not need a failed task runs
keep = true             # a task's pane stays when it ends: done, or its exit code
layout = "cards"        # the tasks' panes: cards, carousel, tabbed, stacking, splitv, splith
# workspace = 5         # open them there, 1 to 10; a layout or workspace the session has not refuses the plan

[task.fetch]
run = "git pull"

[task.build]
run = "cargo build"
needs = ["fetch"]
retry = 1               # once more if it fails
timeout = "10m"         # Ctrl+C past it, the pane closed 5 s later: a failure, whatever its exit code
cwd = "~/src/app"
env = { RUST_LOG = "info" }

[task.test]
run = "cargo test"
needs = ["build"]
```

```console
$ imux dag --dry-run plan.toml          # the levels: what starts together (tasks joined by pipes in one)
$ imux dag -t work plan.toml            # run it in session work
start fetch in pane 2: git pull
done  fetch in 1.2s
start build in pane 3: cargo build
…
```

Tasks can stream into each other (use case U2), and wait for a person
(U7):

```toml
[task.produce]
run = "make test 2>&1"
[task.filter]
run = "grep -i fail"
[task.deploy]
run = "./deploy.sh"
needs = ["filter"]
approve = "Deploy to production?"   # y or n in a pane that asks

[[pipe]]
from = "produce.stdout"     # TASK.output | stdout | stderr | events | CHANNEL
to = "filter.input"         # TASK.input | TASK.CHANNEL | "-" (printed) | "file:PATH"
eof = true                  # the filter's input ends when produce's output does
[[pipe]]
from = "filter.output"
to = "-"
match = "FAIL"              # only lines holding this
```

A task's name is letters, digits, `-` and `_` (a `.` ends it in a
pipe's end). No word of a plan that is shown (`approve`, `cwd`, an
`env` name, a pipe's end or `match`…) may hold a control character, an
escape sequence that would act on the terminal it is shown in: a tab
may. `run` is a script, shown only escaped: its lines (`\r\n` too) and
escapes (`printf "\e[32mok"`) are fine. An `env` value is never shown,
only given to the task: it may hold lines (a certificate, JSON). Only
NUL, which no program can be given, is refused in either. A cycle is
told by the tasks on it only. The run's summary says why each task failed (`exit 2`, `killed (Killed)`,
`refused`, `not started: …`). A task tried again after the tasks feeding it have ended is
given what their pipes carried (up to 16 MiB a pipe), then its input's
end. Tasks joined by pipes start together: each opens at a gate,
the pipes connect, and the gates open once every reader listens, so
nothing is lost; a task cannot need one it is piped to, nor a cycle run
through pipes. A task piped from `stdout` or `stderr` has them apart (stderr shown
in red in its pane); a task fed by a pipe does not echo its input.

The tasks' panes open beside each other as stacked cards named by their
tasks; a task that fails skips what needs it, and the run exits 1. Each
task's state is published on the kernel as `dag.task` (`approving`,
`running`, `retrying` with the failed attempt's `code`, `done`, `failed`,
`skipped`; every task ends one of the last three: a `failed` with no
exit code has `why`, `refused` when the person said no to its approval),
and each task sees
`IMUX_DAG_TASK`.
A task's pane that fails weighs on the tree as any failure does (its
program's exit code, imux being its parent): the cards' container and
the workspace take the weight's colour, and `]e` goes to it while its
pane is kept (`keep = true`). `pane.failed` and `pane.errors` give the
same to another orchestrator or an agent.
`examples/dag/` has plans to try (`demo.toml`, `pipes.toml`,
`approve.toml`).

As an extension, `imux dag --serve` runs plans from imux's own command
line: `:dag ~/plans/release.toml`, its outcome on the bar. Run either
way, a relative `cwd` and a pipe's relative `file:PATH` are taken from
the plan file's folder (a link's own folder, not its target's), and `~`
is the home folder in both. A plan that is no file (`imux dag
/dev/stdin`, `<(gen-plan)`) takes them from the current folder. While a
served plan runs, its record is kept in
`$XDG_STATE_HOME/imux/dag/runs/ID/` (made as the session's first run
begins), `ID` the session's own (random, given as it starts, kept
through `imux rename` and saved with its layout, so the session brought
back after a crash is the same one; `session_id` of `session.metrics`):
a dag extension of the same session started after one that was killed
mid-run, or after the session itself was, closes the panes of the tasks
it left running and publishes those tasks and the run `failed`, `why`:
"the dag extension ended mid-run". A served task's pane brought back
from the saved layout waits at its gate, its program never run again
with no run behind it, until that extension closes it (or you do); a
pane of a plan run from a terminal, which keeps no record, comes back
running its task, as any pane does. Another session, or a later one of
the same name started afresh, never takes that record for its own. Nor
does a layout copied under another name: a live session holds its id
(a lock, `$XDG_STATE_HOME/imux/ids/ID.lock`), and one started from the
copy while it lives is given an id of its own, so ending it forgets
nothing of the first's. A session brought back under an id that is not
its layout's (the copy's), or whose layout `imux forget` took as it
started, has no record behind its panes: they come back running their
programs, as an imported layout's do, never waiting at a gate for ever.
A finished task's kept pane is in the record too, kept (as over) after
the run while such a pane is there: brought back from the layout, it
is closed by the next dag extension (its output is not saved, and its
task never runs again); the record goes once its kept panes are closed.
A served task's program waits at its pane's gate until the
record names its pane, so a kill at any moment leaves no task running
that the record does not lead to. Each run's id (`PLAN-MILLISECONDS`,
`-2` and on when two begin together) is its own. A rename cuts off no
run: the extension is told the new name (`session.renamed`) and runs on.
(A plan run by `imux dag PLAN` in a terminal keeps no record: killed,
its tasks run on; the lock it claimed its id with is removed by the
next dag extension.) The folder goes when the session is ended on
purpose (once the runs in it have ended with it), or its saved layout is
forgotten (`imux forget NAME`), but never while a run in it still runs,
a live session holds its id, or another saved layout (a copy) names
it; another session's, untouched for seven days with no run in it
still running, is removed as a dag extension starts.

When the session has no room for a task's pane (the default `keep =
true` keeps every finished task's pane), the tasks' container becomes
tabs, which hold any number (no room for the first task's pane: it and
the focused pane share that pane's place, as tabs, gone again once the
tasks' panes close; the session does this for any extension that asks,
`pane.open`'s `"room": "tabs"`, and never moves the focus or ends a
pane shown fullscreen to do it);
failing that, the oldest finished task's
kept pane is closed, and the next, until the new one opens.

dag is **switched off by default**: it runs a plan's commands, so a
session runs none until its config says so. Put `service dag on` in
`~/.config/imux/config` (then `imux reload`, or `$mod+Shift+c`). While it
is off, the session refuses every program joining as dag, so `imux dag
PLAN`, `:dag`, the `dag.*` methods and runs left by a crash all run
nothing and say how to switch it on. `imux dag start` is refused too, and
`imux dag enable` says the config still keeps it off. Nothing of dag runs
or is checked while it is off: the session checks only when a program
joins.

```sh
imux dag enable      # with every session from now (imux dag start: this one)
```

## Fleet: imux fleet

`imux fleet` (`crates/imux-fleet`) brings machines into panes: servers
over SSH (your keys, your `~/.ssh/config`), Kubernetes pods through
`kubectl exec`, Docker containers through `docker exec`. A node's shell,
a command across tagged nodes as a deck of held panes with their exit
codes summed up, a node's own imux session attached (use cases U3, U5,
U8).

```toml
# ~/.config/imux/fleet.toml
[node.web1]
ssh = "deploy@web1.example.com"
tags = ["web", "prod"]
[node.db1]
ssh = "db1"                 # a Host in ~/.ssh/config
tags = ["db", "prod"]
options = ["-J", "bastion"]
[node.api]
kube = { pod = "api-0", context = "prod", namespace = "web", container = "app" }
[node.dev]
docker = "dev-db"
[node.laptop]
mesh = "laptop"             # a peer in mesh.toml: imux mesh run reaches it

# Nodes found when the fleet loads (a node written above wins):
[source.ssh]                # every Host in ~/.ssh/config, tagged ssh
[source.kube.prod]          # running pods: prod/api-0, tagged kube, prod
context = "prod"
namespace = "web"
selector = "app=api"
[source.docker]             # running containers: docker/NAME, tagged docker
filter = "label=env=dev"
[source.command.aws]        # any program printing a node a line, as JSON:
command = ["~/bin/ec2-nodes"]   # {"node": "web1", "ssh": "ec2-user@10.0.0.5", "tags": ["eu"]}
```

```sh
imux fleet enable      # with every session from now (imux fleet start: this one)
```

```console
:fleet run tag:web uptime           # a pane a web node, as cards; bar: fleet run: 3/3 ok
:fleet run web1,db1 df -h
:fleet open db1                     # a shell there
:fleet attach web1 work             # web1's imux session work, in a pane
$ imux call fleet.result '{"run":"run-1765432100000"}'   # the name fleet.run answered
```

A run is named by when it began (`run-` and the milliseconds), so a name
never comes twice, the extension restarted or not. Every node's pane
opens first, its command waiting at a gate; only once all are open does
any command start: a pane the session will not open closes the rest, and
the command runs on no node. Past what cards hold on the screen, the
run's panes become tabs, which hold any number; with no room on the
screen even for the first, the run and the focused pane share that
pane's place, as tabs, which go again once the run's panes close. The
deck is made of the run's own panes, never of the pane you are in: the
focus, and a pane shown fullscreen, stay as they were. `fleet.result`'s `seconds` is how long the run
took, from its start to its last node's end (to now while one runs). A
node's result is `ok`,
`failed` with its `exit_code`, or `killed` with the `signal` when the
session says a signal ended it. (A gated pane runs its command through
imux's wrapper, which dies of the signal its command died of: a node's
program killed by `kill -9` is `killed`, never exit 137.)

Selectors: names (`web1,db1`), tags (`tag:web`, `tag:web+prod` for
every tag), `all`: `:fleet run tag:kube+prod env | grep VERSION` asks
every API pod at once. Typed after `:fleet run`, the selector goes on
past a space after a comma or a `+` (`:fleet run web1, db1 uptime` runs
`uptime` on both), and a name with a space in it is written in double
quotes (`:fleet open "my host"`, `:fleet run "my host",web1 uptime`); a
name with a comma or a double quote in it is no name. A source that has
not answered in 20 seconds is stopped, well inside the minute a call
(`imux call fleet.reload`) waits. A command source makes any inventory a fleet, a
cloud's for one:

```sh
#!/bin/sh
# ~/bin/ec2-nodes: running EC2 instances, by their Name tag.
aws ec2 describe-instances --filters Name=instance-state-name,Values=running \
  --query 'Reservations[].Instances[].[Tags[?Key==`Name`]|[0].Value,PrivateIpAddress]' \
  --output text |
  awk '{ printf "{\"node\":\"%s\",\"ssh\":\"ec2-user@%s\",\"tags\":[\"ec2\"]}\n", $1, $2 }'
```

A line a source prints gives a node's `node`, one of `ssh`, `kube`,
`docker` or `mesh`, and `tags`, and nothing else: what a source prints
is data, so it cannot give `options` (an `-oProxyCommand=...` there
would run a program on this machine), a key it does not know is
refused, and a name that starts with `-` is not a name; a name or tag
with a control character (a terminal's escape sequence, shown in a
pane's name) is refused, from a source or the inventory. Options are the
inventory's own (`[node.NAME] options = [...]`). A name the inventory
has keeps the inventory's node; a name two sources find keeps the
first's, and says so. `fleet.reload` finds the pods and containers
again, and says what a source could not reach.

Plans and agents reach the fleet too (use case U9): an `imux dag` task
with `node = "web1"` runs there (in its `cwd` there), and
`agent.spawn` / `spawn_agent` with `"node": "web1"` starts the agent CLI
on that server, so an orchestrating agent runs sub-agents across
machines, every one in a pane you watch. (A task's `env` reaches the
local `ssh`, not the server: set what the server needs in its command.) The methods are `fleet.nodes`, `fleet.open`,
`fleet.attach`, `fleet.run`, `fleet.result`, `fleet.reload`; a finished
run is published as `fleet.run.done`.

### Changing the inventory from imux

```sh
imux fleet add web1 --ssh deploy@web1 --tag web --tag prod
imux fleet add api --pod api-0 --context prod --namespace web
imux fleet add db1 --ssh admin@db1 --option -p --option 2222
imux fleet tag web1 canary
imux fleet untag web1 canary
imux fleet remove db1
imux fleet reset                  # fleet.toml again
```

The first change copies `fleet.toml` into the store (`imux store`), and
from then the store's inventory is the fleet of every session on the
machine: the fleet extension, plans' and agents' nodes. Each change is
told (`fleet.changed`) and the fleet reads it at once. The store also
keeps a copy, `$XDG_STATE_HOME/imux/fleet.toml`, written as it opens and
with every change: a session whose store does not answer (another
session's holds the database) reads that copy, and reads it again when
it changes, never the `fleet.toml` the store took over from. A store
that answers with an error (none in time, its database failing) is
said, never taken for none. `fleet.toml` is read again only after
`imux fleet reset`, and when no store has kept an inventory. A
change is checked as the inventory is read, and refused whole if it
would not read. Changing it is an admin's (`store.fleet.edit`,
`store.fleet.reset`): a node's options are words of the program that
reaches it. Reading it (`store.fleet`) needs an operator. Only nodes
written are changed; one a source finds is added to be tagged. The
fleet started with `--inventory FILE` reads that file only.

## Mesh: imux mesh

Sessions on other machines, reached over libp2p instead of SSH: QUIC (or
TCP with Noise and Yamux), encrypted and authenticated by each node's key.
The design and threat model come first: [docs/mesh.md](mesh.md).
This is its first step: static peers, calls both ways.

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
bytes a second (default 4096), and the session's bar shows who is
typing where (`⌨ ci → pane 4`). Every request answered is published as
`mesh.audit` (which `imux store` keeps a copy of), and always written
to `$XDG_STATE_HOME/imux/mesh/audit.log` (moved to `audit.log.1` past
16 MiB): who, which method, which pane, how it went, never what was
typed or read. `mesh.peers` lists this node's ID, where
it listens and its peers.

A pane's streams reach across too, as bytes, on libp2p streams of their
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
bootstrap = ["/dns4/hub.example.com/udp/4001/quic-v1/p2p/12D3KooW…"]  # Kademlia
relays = ["/dns4/relay.example.com/udp/4001/quic-v1/p2p/12D3KooW…"]   # behind NAT
mdns = true                     # allowed peers on the LAN (default off)
relay = true                    # serve as a relay for allowed peers
pnet = "~/.config/imux/mesh/swarm.key"   # imux mesh pnet-key > it; TCP only
```

A peer with an `id` and no `addr` is looked up through the bootstrap
nodes (they hold peer IDs and addresses, nothing else); a node behind NAT
is reached through a relay it reserves (`addr = ["…/p2p/RELAY/p2p-circuit/p2p/ID"]`,
or found by lookup), and the connection is made direct when it can be.
A bootstrap node or relay must be allowed by the nodes using it, but
needs no rights there: `role = "none"` lets a peer connect and call
nothing. With `pnet`, a stranger cannot finish even a handshake.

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
imux call mesh.say '{"text":"deploying at 5"}'     # every node's bar shows it
imux call mesh.publish '{"topic":"build.done","data":{"ok":true}}'
imux call mesh.revoke '{"peer":"ci","why":"key leaked"}'   # here, and told
imux call mesh.reload                               # the configuration read again
```

While `imux store` runs, the mesh keeps its records in its database
rather than in files: its configuration (mesh.toml is taken in the first
time, when the store has none, and is from then on only the fallback),
the revocations (joined with any the files hold: never fewer), the audit
trail, each peer's last state, and where each session's node takes the
machine's shell commands. Without a store, the files are used as
before; one that comes up later takes them over. On a machine with a
YubiKey, the node's own key is kept there sealed to it, opened with a
touch and its PIN (`imux mesh key seal|list|export|import`, `imux mesh unlock`,
[docs/mesh.md](mesh.md#where-its-records-are-kept)); without one it
stays in its file. The CA's and people's keys stay in files, or on a
YubiKey.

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
and for good (kept in the store, else in `$XDG_STATE_HOME/imux/mesh/revoked`), here and on
every node that lets the revoker publish `revoke`. Nothing heard runs a
command by itself: a session reacts to `mesh.event.*` only as its own
config or extensions say.

## Agents: imux agents

`imux agents` (`crates/imux-agents`) runs AI agent CLIs in panes, each in
a git worktree of its own, for you to watch and for another agent to
drive (use case U4). As an extension:

```sh
imux agents enable      # with every session from now (imux agents start: this one)
```

It provides `agent.spawn`, `agent.list`, `agent.read`, `agent.answer`,
`agent.stop`, `agent.result` and `agent.remove`, the MCP tools
`spawn_agent`, `list_agents`, `read_agent`, `answer_agent`, `stop_agent`,
`agent_result` and `remove_agent` (so Claude, through `imux mcp`, starts
and runs its sub-agents in panes you watch), `:agent PROMPT` on the
command line, a bar segment (`agents: 2 working, 1 NEED YOU`) and
`agent.*` events. Each agent's screen says its state: working, waiting
for an answer, waiting for a person (only you answer those: an
orchestrator's answer is refused), done or failed. `agent.result` gives
its output (all it wrote, as text, from its first byte: the newest
256 KiB, whatever its pane's size or scrollback) and its worktree's changes (status, stat, diff from where it
began).

```toml
# ~/.config/imux/agents.toml (all optional)
max_agents = 4          # at once
time_budget = "30m"     # Ctrl+C past it, its pane closed 5 s later: a failure
token_budget = 2000000  # stopped the same way past that many tokens
total_token_budget = 10000000  # all agents together: every one stopped, no more start
worktrees = true        # $XDG_STATE_HOME/imux/worktrees/REPO/AGENT, branch imux/agent/AGENT

[profile.claude]        # built in: claude, codex, aider, gemini
command = ["claude", "--", "{prompt}"]   # after --: never a flag
usage = "claude"        # its tokens read from Claude Code's session files
# a flag's value as --task={prompt}: with no prompt the word goes, as the --
waiting = ["Do you want", "❯ 1."]

[[auto]]                # answered without asking
when = "Trust this folder"
answer = "1"

[[escalate]]            # for a person only (added to git push and rm -rf, always)
when = "kubectl apply"
```

A prompt whose screen holds an `escalate` phrase anywhere waits for a
person, and `agent.answer` weighs the screen again as it answers.

A prompt is one argument of the agent CLI's command, and the system
takes one of 128 KiB at most: a longer one is refused as it is given
(write it to a file and give a prompt naming it). Started again (`imux
agents stop`, then `start`, or killed), the extension takes on the
agents still in their panes: listed, watched and counted against
`max_agents` as before, with their profile, prompt and worktree, their
output kept from then on. A rename does not start it again: told the
new name (`session.renamed`), it runs on. It knows them by its record,
`$XDG_STATE_HOME/imux/agents/ID.json`, `ID` the session's own (as
dag's: kept through a rename and with the saved layout, never another
session's), each agent's pane, title, profile, state and, once it
ended, its exit code, written as agents are spawned, change state, end
and are removed (none while there are none): a pane is taken on only
when it is the pane recorded, of the same number and title. A session
brought back after a crash brings its agents' panes back waiting at
their gates: the extension takes them on and lets those still running
run, their transcripts reading from the first byte; an agent recorded
as ended is never run again: its pane brought back is closed, and it is
listed as it ended (`done`, `failed`, its exit code). A record that does not
read is set aside as `ID.json.unreadable` (`-2`, `-3` and on when one
is there already), and the extension says so (in its log), never
written over. The record goes when the session is ended on purpose or
its saved layout is forgotten (`imux forget NAME`), unless a live
session holds its id or another saved layout (a copy) names it; another session's,
and those set aside, not written for seven days,
are removed as an agents extension starts. A pane only titled `agent
NAME` is never taken for an agent.

Tokens are counted from the files the agent's CLI keeps of its own
session, never from its screen: exact, as the CLI itself counted them.
Claude Code's (`usage = "claude"`, the built-in claude profile's) are
read: imux starts it with `--session-id` (one of its own, or the one in
`args`) and reads `~/.claude/projects/*/ID.jsonl` and its sub-agents'
files (`$CLAUDE_CONFIG_DIR` in place of `~/.claude`), each reply counted
once. `agent.list` gives each agent's `tokens` (`input`, `output`,
`cache_write`, `cache_read`, `total`); a budget counts `total`, cache
reads included. They are read only while a token budget is set, or when
`agent.list` or `agent.result` asks. Not counted, so not held to a token
budget: an agent on another server (`node`), one told to go on with a
session it had (`--resume`, `--continue`), and a CLI whose files imux
does not read (codex, aider, gemini, a command of your own); for those,
the CLI's own limits (`spawn_agent`'s `args`: `["--max-turns", "20"]`).
`total_token_budget` counts every agent's, ended and removed ones too,
for as long as the extension runs.

## History: imux store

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
database is the person's alone (`0700`), and `input-history off` in the
config keeps nothing.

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
(`{"session":"work"}`), a pane's number being its session's own. The
input history (`store.typed`) is every session's unless one is named.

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

## Search by meaning: imux search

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
