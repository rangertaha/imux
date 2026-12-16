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

![imux: services, recorded](casts/services.svg)

The kernel measures every service alike, where its messages pass: no
service counts itself. `imux services` and `kernel.services` give the
same measurements, each service's `meter`.

## The services, a page each

- [DAG orchestration: imux dag](dag.md)
- [Fleet: imux fleet](fleet.md)
- [Mesh: imux mesh](mesh-service.md)
- [Agents: imux agents](agents.md)
- [History and search: imux store and imux search](store.md)
