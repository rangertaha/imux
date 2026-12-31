# Fleet: imux fleet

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
:fleet run tag:web uptime           # a pane a web node, as cards; a notice at the end: 3/3 ok
:fleet run web1,db1 df -h
:fleet open db1                     # a shell there
:fleet attach web1 work             # web1's imux session work, in a pane
$ imux call fleet.result '{"run":"run-1765432100000"}'   # the name fleet.run answered
```

![imux: fleet, recorded](casts/fleet.svg)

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

## Changing the inventory from imux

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
told (`store.fleet.changed`) and the fleet reads it at once. The store also
keeps a copy in imux's own encrypted database (with no keychain, in
`$XDG_STATE_HOME/imux/fleet.toml`), written as it opens and with every change: a session whose store does not answer (another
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
