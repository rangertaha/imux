# imux-fleet

`imux-fleet` is the fleet: the machines imux reaches, each named and
tagged. A node is a server over SSH, a Kubernetes pod (`kubectl exec`),
a Docker container (`docker exec`), or a mesh peer (`imux mesh run`).
`imux fleet` is an extension of one session, with the `operator` role:
it opens a node's shell in a pane, runs a command across nodes as a
deck of held panes with their exit codes summed up, and attaches a
node's own imux session.

It is part of the `imux` program (`imux fleet`), always built in. Its
library is used by [imux-dag](imux-dag.md) and
[imux-agents](imux-agents.md) too: a task or an agent with a `node` runs
there through `Fleet::remote`.

The walk through it, with a cloud inventory script, is in
[imux's own extensions](../fleet.md#fleet-imux-fleet). This page is
the crate's map: the inventory, the sources, the selectors, the
commands and methods, and the library.

![The inventory and the sources give named, tagged nodes; each is reached by ssh, kubectl, docker or imux mesh run](../diagrams/crate-imux-fleet-reach.svg)

## Running it

```sh
imux fleet enable      # with every session from now
imux fleet start       # in this session only
imux fleet status
```

`imux fleet` is the extension itself. `imux fleet add`, `tag`, `untag`,
`remove` and `reset` change the inventory from the shell; from the first
change the store's copy is the fleet, and `fleet.toml` is read again only
after `reset` ([Fleet](../fleet.md)). Its options:

| option | what it does |
|---|---|
| `-t`, `--target SESSION` | the session (default: the one this runs in, else `0`) |
| `--inventory FILE` | the inventory (default `$XDG_CONFIG_HOME/imux/fleet.toml`) |
| `--imux PATH` | the imux program (default: beside this one, else `imux` on `PATH`; or `IMUX_BIN`) |

With no inventory at the default place, the fleet is empty. One named
with `--inventory` that is not there is an error. What a source could
not do is said on stderr, and the fleet loads without it.

## The inventory: fleet.toml

```toml
[node.web1]
ssh = "deploy@web1.example.com"
tags = ["web", "prod"]

[node.db1]
ssh = "db1"                      # a Host in ~/.ssh/config
tags = ["db", "prod"]
options = ["-J", "bastion"]

[node.api]
kube = { pod = "api-0", context = "prod", namespace = "web", container = "app" }

[node.dev]
docker = "dev-db"
options = ["-u", "postgres"]

[node.laptop]
mesh = "laptop"                  # a peer's name in mesh.toml
```

`[node.NAME]`:

| setting | what it is |
|---|---|
| `ssh` | what `ssh` takes: `user@host`, or a `Host` of `~/.ssh/config` |
| `kube` | a pod: `pod`, and `context` (default the current one), `namespace` (default the context's), `container` (default the pod's first) |
| `docker` | a container's name |
| `mesh` | a mesh peer's name (`imux mesh run` reaches it) |
| `tags` | its tags, for selectors |
| `options` | more arguments for the program reaching it (`-p 2222`, `-J bastion` for ssh; `-u root` for docker) |

A node has exactly one of `ssh`, `kube`, `docker`, `mesh`. Unknown keys
are refused.

What is checked as the inventory is read:

- A host, pod, context, namespace, container or peer is a word of its
  own: not empty, no spaces around it, no control character, and not
  starting with `-` (it would be taken for an option, as
  `-oProxyCommand=...`).
- A node's name has no comma or double quote, no spaces around it, no
  control character, and is not `all` or `tag:…`: a selector can give
  every name.
- A tag has no control character (a tag is shown, and would be an
  escape sequence).

## Sources: nodes found

```toml
[source.ssh]                  # every Host of ~/.ssh/config
[source.kube.prod]            # running pods, as prod/POD
context = "prod"
namespace = "web"
selector = "app=api"
[source.docker]               # running containers, as docker/NAME
filter = "label=env=dev"
[source.command.aws]          # a program printing a node a line
command = ["~/bin/ec2-nodes"]
```

| source | settings | its nodes | their tags |
|---|---|---|---|
| `[source.ssh]` | `config` (default `~/.ssh/config`), `tags` | each `Host` alias that is not a pattern (`*`, `?`, `!`) | `tags`, default `["ssh"]` |
| `[source.kube.NAME]` | `context`, `namespace`, `selector` (a label selector), `container`, `tags` | each running pod, as `NAME/POD` | `kube`, `NAME`, then `tags` |
| `[source.docker]` | `filter` (what `docker ps --filter` takes), `tags` | each running container, as `docker/NAME` | `docker`, then `tags` |
| `[source.command.NAME]` | `command` (the program and its arguments; `~/` expanded), `tags` | each line it prints | `NAME`, then `tags` |

A command source prints one JSON object a line:

```json
{"node": "web1", "ssh": "ec2-user@10.0.0.5", "tags": ["eu"]}
```

It gives `node`, one of `ssh`, `kube`, `docker`, `mesh`, and `tags`;
nothing else. What a source prints is data: it cannot give `options`, a
key it does not know is refused, and its names and words are checked as
the inventory's are.

The sources are asked at once, each on a thread of its own. A program
has 20 seconds and may print up to 16 MiB; it runs in a process group of
its own, stopped whole when it is late and once it ends, so nothing it
left running outlives it. A name the inventory writes keeps the
inventory's node. A name two sources find keeps the first's, and says
so.

## Selectors

| selector | names |
|---|---|
| `web1` | one node |
| `web1,db1` | those nodes, in order, each once |
| `tag:web` | every node tagged `web` |
| `tag:web+prod` | every node tagged `web` and `prod` |
| `all` | every node |

Typed after `:fleet run`, the selector goes on past a space after a
comma or a `+` (`web1, db1 uptime` runs `uptime` on both), and a name
with a space in it is written in double quotes (`"my host",web1`).
The selector ends at the first other space; the rest is the command,
its spacing kept.

## How a node is reached

| way | a shell (`fleet.open`) | a command LINE |
|---|---|---|
| `ssh` | `ssh -t OPTIONS -- HOST` | `ssh -t OPTIONS -- HOST LINE` |
| `kube` | `kubectl [--context C] [-n N] exec -it POD [-c C] OPTIONS -- sh -c SHELL` | the same, `sh -c LINE` |
| `docker` | `docker exec -it OPTIONS NAME sh -c SHELL` | `… NAME sh -c LINE` |
| `mesh` | `imux mesh run --tty OPTIONS PEER -- sh -c SHELL` | `… PEER -- sh -c LINE` |

`SHELL` is a login shell: `bash -l` when the node has bash, else
`sh -l`. The host or peer comes after `--`, never taken for an option.

## Commands in a session

| command | what it does |
|---|---|
| `:fleet run SELECTOR COMMAND` | `COMMAND` on every node selected, a held pane each, as cards |
| `:fleet open NODE` | a shell on the node, in a pane |
| `:fleet attach NODE [SESSION]` | the node's own imux session in a pane (`imux attach -t SESSION`, or `imux`) |
| `:fleet nodes` | every node and its tags, on one line |

```console
:fleet run tag:web uptime          # a notice: fleet run uptime: 3/3 ok
:fleet run web1, db1 df -h
:fleet open "my host"
:fleet attach web1 work
```

## Methods it serves

| method | role | parameters | answer |
|---|---|---|---|
| `fleet.nodes` | viewer | | each `{node, via, at, tags}`: `via` is `ssh`, `kube`, `docker` or `mesh` |
| `fleet.result` | viewer | `run` | `{run, command, seconds, nodes}`; each node `{pane, state, exit_code, signal?}` |
| `fleet.open` | operator | `node, command?` | `{node, pane}`: a shell, or `command` there |
| `fleet.attach` | operator | `node, session?` | `{node, pane}`, the pane named `NODE imux` |
| `fleet.run` | operator | `command, nodes?` (default `all`) | `{run, panes}`: the run's name, each node's pane |
| `fleet.reload` | operator | | `{nodes, said}`: the inventory read and the sources asked again |
| `command.fleet` | operator | `args` | `:fleet` |

```sh
imux call fleet.nodes
imux call fleet.run '{"nodes":"tag:web","command":"uptime"}'
imux call fleet.result '{"run":"run-1765432100000"}'
imux call fleet.reload
```

A node's `state` in a result is `running`, `ok` (exit code 0), `failed`
with its `exit_code`, or `killed` with the `signal` when the session
says a signal ended it. A pane closed before its program ended counts
as ended, its code unknown, so the run still finishes.

## A run

![fleet.run: every node's pane opens at its gate; once all are open the gates open; exit codes summed](../diagrams/crate-imux-fleet-run.svg)

1. Every selected node's command is made first: a node that cannot be
   reached stops the run before any pane opens.
2. Each node's pane opens held, its program waiting at a gate, named
   `NODE: COMMAND`. The first is put in a deck of cards of its own; the
   rest open after it. With no room, the session makes them tabs. If
   one will not open, the rest are closed and the command runs nowhere.
3. Once all are open, the run is recorded, then the gates are opened,
   16 at a time. A gate that will not open closes its pane.
4. As each pane's program exits (`pane.exited`) or its pane closes
   (`pane.closed`), its node's part ends. When all have, the run's
   result is published as `fleet.run.done`.

A run is named `run-` and the milliseconds it began, one more when two
begin within one, so a name never comes twice across restarts. The last
100 runs are kept for `fleet.result`. A run's end is a
notice: `fleet run uptime: 3/3 ok`, or a warning naming the nodes that
failed, `fleet run uptime: 2/3 ok, failed: web2 (exit 3)`.

## The library

| item | what it is |
|---|---|
| `Fleet` | the inventory: `nodes` by name, `sources` |
| `Fleet::read(text)` | an inventory parsed and checked |
| `Fleet::find(ssh_config, run)` | the sources' nodes added; what they could not do, as lines |
| `Fleet::select(selector)` | the node names a selector gives |
| `Fleet::reach(name, command, tty)` | the words that reach a node: a shell, or a command line |
| `Fleet::remote(name, words, cwd)` | `words` quoted and run there with a terminal, in `cwd` (a leading `~` left for the remote shell) |
| `Node`, `Way`, `Kube` | a node: one way, its tags, its options |
| `Sources`, `SshSource`, `KubeSource`, `DockerSource`, `CommandSource` | the sources |
| `Word` | a checked word passed to a program |
| `load(path)`, `load_default()`, `default_path()` | the inventory read, its sources asked |
| `split_selector(line)`, `unquoted(name)` | a selector told from the command after it |
| `ssh_hosts(config)` | an SSH config's `Host` aliases, as OpenSSH reads them |
| `run_program(words)` | a source's program run, with its time and size limits |
| `quote(word)` | a word quoted for a POSIX shell |

```rust
let fleet = imux_fleet::load_default()?;
let words = fleet.remote("web1", &["make".into(), "test".into()], Some("~/src"))?;
// ssh -t -- deploy@web1.example.com 'cd ~/src && make test'
```
