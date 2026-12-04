# imux

An i3-style tiling terminal multiplexer: tmux's sessions, i3's tree.
Workspaces, split/tabbed/stacked containers and floating panes hold
terminals; a server keeps a session alive while clients attach and
detach; Rune scripts configure it and add commands, hooks and panes.

Built on **ctm**, the component tile manager, in `crates/`:

| crate         | what it is                                                  |
|---------------|-------------------------------------------------------------|
| `ctm-core`    | the tree, commands, keys, vim-grammar keymaps, i3 config    |
| `ctm`         | the manager, the `Component` trait, the chrome              |
| `ctm-app`     | the terminal loop, signals, clipboard                       |
| `ctm-data`    | background feeds and the loop's waker                       |
| `ctm-widgets` | widgets to build panes from                                 |

## Status

1. [x] Workspace; ctm hooks for terminal panes: raw key passthrough
   (`Component::raw_keys`/`key`), bracketed paste (`paste`), panes that
   end (`ended`, `Manager::reap`), and `pane <line>` to reach the focused
   pane from a `$mod` key.
2. [x] Terminal pane: a PTY and vt100, in process.
3. [x] Server and client: named sessions, attach and detach.
4. [x] Rune: config, commands and keybinds, event hooks, plugin panes.

## Install

Each release on [GitHub](https://github.com/rangertaha/imux/releases)
carries every program built for Linux (x86_64, aarch64; glibc 2.35 or
later), macOS (Apple silicon, Intel) and Windows (x86_64), the core
alone for FreeBSD, and `SHA256SUMS`:

```console
$ curl -LO https://github.com/rangertaha/imux/releases/download/v0.0.1/imux-0.0.1-x86_64-unknown-linux-gnu.tar.gz
$ grep x86_64-unknown-linux-gnu SHA256SUMS | sha256sum -c   # SHA256SUMS from the same release
$ tar xzf imux-0.0.1-x86_64-unknown-linux-gnu.tar.gz
$ install -m755 imux-0.0.1-x86_64-unknown-linux-gnu/imux* ~/.local/bin/
```

Or from the source, with Cargo and Rust 1.95 or later (a clone builds
with the toolchain `rust-toolchain.toml` pins):

```console
$ cargo install --locked --git https://github.com/rangertaha/imux imux   # and imux-dag, imux-agents, ...
$ make install                                                         # in a clone: every program to ~/.local/bin
```

imux is not on crates.io yet: it builds with patched `vt100` and
`libp2p-swarm` (`vendor/`), which a crates.io package cannot carry.

A release is a tag: with the workspace's version set in `Cargo.toml`,
`git tag v0.0.1 && git push origin v0.0.1` runs
`.github/workflows/release.yml`, which builds each platform with
`contrib/release/package.sh` (`make dist` does the same for this machine)
and publishes the release. Started by hand, the workflow only builds and
keeps the archives as the run's artifacts.

## Use

```console
$ imux                          # attach to session 0, starting it if needed
$ imux new -s work              # a new session named work
$ imux new -s logs -d -- htop   # started detached, running htop
$ imux ls                       # the running sessions
$ imux attach -t work           # back to one (alias: a)
$ imux attach -r -t work        # watch it: q or Escape detaches
$ imux rename -t work dev       # rename one
$ imux kill -t work             # end one, every program in it
```

A shell script drives a session as tmux's commands do (`-t` names it:
by default the one it runs in, else 0; `-p` a pane, else the focused):

```console
$ imux send-keys -t dev 'make test' Enter   # keys by name (C-c, Up, F5) or text
$ imux capture -t dev -S 100                # what a pane shows, 100 lines back
$ imux open -t dev -c ~/src -- htop         # a terminal beside the focus: its number
$ imux panes -t dev [--json]                # the panes
$ imux cmd -t dev layout tabbed             # any line of the command line
$ imux reload -t dev                        # read the config again
$ imux popup -t dev -- lazygit              # a floating terminal, gone when it ends
$ imux pane -t dev -p 2 clear               # one of a terminal's commands
$ imux sub chat.*                           # messages under a topic, as they come
$ imux pub chat.room hello                  # from any pane; stdin's lines without words
```

On the command line, `:host popup CMD` opens a popup, `:host sessions`
the session chooser, `:host switch NAME` and `:host new-session NAME`
move this client.

### Views: each client its own layout

A session's panes are one pool; each attached client arranges and sees
them in a **view** of its own: its own workspaces, layouts, focus and
floating panes. A view has a name (`imux attach -t work --view alice`;
by default the session's first, its starter's), comes back as it was
when reattached, and is saved with the session. A new view starts with a
shell; the other views' panes are a search away (`$mod+Shift+i`,
`$mod+Shift+f`), and bringing one in leaves it in the others too.

| on the command line | does |
|---|---|
| `:view follow NAME` | mirror another view live, read-only (`Escape` or `q` leaves); its people are asked first |
| `:view follow NAME type` | mirror it and type into it: pair work |
| `:view copy NAME` | arrange your own view as theirs |
| `:view leave` | back to your own view |
| `:hide` (`$mod+-`) | take the pane out of your view: it runs on, findable |

A pane shown in several views is sized by the view it was last focused
or typed in; the others draw it cropped or padded. A pane no view shows
keeps running and is closed after `set $unshown_ttl 24h` (`0`: never),
with a warning first. `imux views` lists the views, who is in each, who
follows whom.

A session is a server of its own (a socket in `$XDG_RUNTIME_DIR/imux/`,
or `$IMUX_DIR`): its programs run on while no terminal is attached.
Several terminals may attach at once; the session takes the smallest
one's size. Programs inside see `IMUX` (the socket) and `IMUX_SESSION`.

A session's layout is saved as it changes, in `$XDG_STATE_HOME/imux/`
(each terminal's program and directory). A session that was *stopped*
(a signal, the machine going down, a crash) keeps it: `imux ls` lists
it, and `imux new -s NAME` brings its panes back (`--fresh` forgets it).
A session that *ended* (`imux kill`, `:kill-session`, its last pane
closed) forgets it.

A pane is titled by its number; a name follows it once it is given one
(the pane menu's Rename, or `label NAME`: `2 · build logs`). Every key
goes to the focused terminal (TERM, the default mode) except a few
`$mod` keys, which are i3's; none is a key a shell edits its line with
(Alt+b, Alt+f, Alt+d, Alt+. stay the shell's) or one a desktop takes.
`$mod+Space` (or `$mod+;`) enters **COMMAND mode**, which is `$mod` held
down: every `$mod` key works there without `$mod` (`v` is `$mod+v`), and
so do the keys TERM leaves to the shells. Escape or `i` goes back to
TERM. `$mod` is Alt unless the config says otherwise (`set $mod Ctrl+a`
makes it a prefix: `$mod+h` is then Ctrl+a, h); the bar and help show
the key it is. Why each key is where it is, and what it would clash
with elsewhere: [docs/keys.md](docs/keys.md).

| in TERM                | does                                        |
|------------------------|---------------------------------------------|
| `$mod+Space`, `$mod+;`  | COMMAND mode (below); Escape or `i` back    |
| `$mod+Return`           | a new terminal beside the focused one       |
| `$mod+h/j/k/l`          | focus left/down/up/right                    |
| `$mod+Shift+h/j/k/l`    | move the pane; a floating one a step across the screen (or drag it by its top border) |
| `$mod+v`                | the next pane opens below                   |
| `$mod+w`, `$mod+Shift+w` | tabbed; tabs at the left (`layout tabbed top\|left\|bottom\|right` puts them on any side) |
| `$mod+z`                | zoom: fullscreen and back, as tmux's        |
| `$mod+1 1 2`            | down the tree: workspace 1, its first child, that one's second (each digit within a second of the last) |
| `$mod+1`…`$mod+0`        | workspace 1…10; with Shift, send the pane there |
| `$mod+t`                | TREE mode: `h`/`l` up to the parent and down to a child, `j`/`k` the next and previous sibling, `g`/`G` the first and last, a digit the child of that number |
| `$mod+r`, `$mod+m`       | RESIZE, MOVE                                 |
| `$mod+o`, `$mod+i`       | focus back, forward                          |
| `$mod+\`, `:Ex`         | the explorer: the files under the pane's directory as a tree (as snacks.nvim's); `j`/`k`, `l` opens, `h` closes, `-` goes up, `/` filters; Enter on a file offers its name, its path (from here, from home), its URI, typed into the terminal |
| `$mod+y`, `$mod+PageUp`  | SCROLL (copy) mode, below                   |
| `$mod+/`                | copy mode, searching up                     |
| `$mod+Shift+p`          | choose a paste buffer                       |
| `$mod+Shift+q`          | close the pane                              |
| `$mod+:`                | the command line                            |
| `$mod+?`                | help                                        |
| `$mod+Shift+d`, `$mod+Shift+e` | detach                                |
| `$mod+Shift+s`          | the sessions: switch to one, or name a new one |
| `$mod+Shift+f`          | find: panes, every pane's output, shell history |
| `$mod+Shift+i`          | the panes and their status: go to one, or bring some here |
| `$mod+Shift+b`          | bring panes here, as stacked cards          |
| `$mod+-`                | hide the pane from this view                |

| in COMMAND             | does                                        |
|------------------------|---------------------------------------------|
| any `$mod` key, bare   | the same: `h` focus, `H` move, `3` workspace, `Q` close, `r` RESIZE |
| `b`, `\|` / `v`, `-`    | the next pane opens to the right / below    |
| `s`, `e`, `c`           | stacked; toggle split; collapse              |
| `x`                     | stacked cards: one open, the rest's titles above and below |
| `Shift+z`, `` ` ``      | a carousel: one pane open and live in the middle, the two before and after it as cards behind it, smaller and fainter the farther; `$mod+h`/`$mod+l` (or a click on a card) turn it |
| `f`                     | fullscreen                                  |
| `d`                     | the launcher                                |
| `u`                     | undo the last close                         |
| `n`, `,`                | rename the pane; its settings               |
| `p`                     | paste the last copy                         |
| `/`                     | find, as `$mod+Shift+f`                     |
| `Tab`, `Shift+Tab`      | focus predicted; workspace predicted        |
| `Ctrl+o`                | focus back                                  |
| arrows, Shift+arrows    | focus; move                                 |
| `Space`, `:`, `?`       | the leader; the command line; help          |
| `Return`                | a new terminal, back to TERM                |
| `Escape`, `i`           | back to TERM                                |

SCROLL mode is copy mode, as vi's: `hjkl`, `w/b/e`, `0 ^ $`, `H/M/L`,
`Ctrl+u/d/b/f`, `gg/G` move a cursor back through the scrollback; `/` and
`?` search down and up (smart case), `n/N` go on; `v` (or Space) and `V`
select, `o` swaps the ends; `y` (or Return) copies the selection, `Y` the
line, to every attached terminal's clipboard and a new paste buffer; `p`
pastes the last; `E` opens the whole scrollback in `$EDITOR`; `q` or
Escape goes back. A session keeps 50 paste buffers (`:pane buffers`).

`$mod+Shift+i` lists every pane with its status: active (focused, shown,
or written to in the last 10 s) or inactive; running a command (the
terminal's foreground program, when it is not the shell) or idle; its
bell, copy mode, workspace, and how long since it wrote. Type to search
it (`inactive`, `running make`, a title); Enter goes to a pane, Tab ticks
several and Enter brings them to the focused pane as a deck of stacked
cards (`$mod+Shift+b` brings even one). `imux panes` prints the same.

`$mod+Shift+f` is a fuzzy finder over the session's panes, every line of
every terminal's output (scrollback and screen: what its programs wrote
to stdout and stderr alike, as a terminal gets both) and the shell's
history (`$HISTFILE`, zsh's, bash's, fish's), floating in the middle of
the screen as search.nvim does: the results above (the best at the
bottom, by the prompt, matched letters coloured), the prompt below them
with how many were found of how many, tabs below that (All, Panes,
Output, History: Tab and Shift+Tab), and beside them a preview of the
row (a line highlighted among the lines around it, a pane by its last
lines). Help (`$mod+?`) floats in the middle too. A pane picked takes the
focus; a line of output floats its pane in the middle of the screen, in
copy mode on that line, highlighted (Escape puts it back in the tiling); a
command from the history is typed into the focused terminal.

The bar at the top holds `IMUX` (the workspace menu), the workspaces,
the mode the focused pane is in (`TERM`, `COMMAND › RESIZE`), and at its
right end the extensions' segments and the clock. The command line shows
over the screen's last row only while it is in use: typing a command, a
message, keys pending. There is no status line; an extension may draw
one later.

`:` (COMMAND mode) types a command on the command line, as Neovim's
does: Tab and Shift+Tab step through the completions, Up and
Down recall the commands run before (those beginning with what is typed),
`Ctrl+w` cuts a word, `Ctrl+u` the line, `Ctrl+c` or Esc cancels. Neovim's
names work: `:q` closes the pane (the session ends with the last), `:qa`
ends it all, `:sp` and `:vs` open a pane below and beside, `:bn` and `:bp`
go to the next and previous pane, `:tabnew`, `:tabn`, `:tabp`, `:tabc`
make, cycle and close workspaces, `:term` opens a terminal, `:h` help,
`:ls` the panes. `:!make test` (or `exec make test`) runs a line where
the focused pane runs: on its host over `ssh -t` when it is on another,
else in its directory, in a pane of its own. The leader's panel (Space, or `$mod+Space Space` in a terminal)
slides up from the foot, the same on every pane.

The `IMUX` at the bar's left end opens the menu, the one there is
(`$mod+Shift+m`, or a right-click on a pane, which focuses it first):
PANE, the active pane's keys, modes and commands (split, float, send to
a workspace, its VIEW); WORKSPACES; MODES: every mode with the key that enters it, the
active pane's own (TERM, SCROLL), COMMAND (`$mod+Space`), MOVE (`$mod+m`),
RESIZE (`$mod+r`), TREE (`$mod+t`) and the config's own modes (the
bar reads `COMMAND › RESIZE` in one); the one on is marked; and
SESSION: Detach, and Kill session, which ends every program in it (as
`imux kill -t NAME` does from outside); and HELP. The item chosen says
on the bottom row what it runs (`:split v`) and its key, so the menu
teaches both.

The mouse goes to a program that asked for it (vim, htop, less with
`--mouse`); hold Shift for imux's own (focus, tabs). Otherwise the wheel
scrolls back, or sends arrows to a full-screen program. A copy (OSC 52)
reaches every attached terminal's clipboard. A pane closes when its program exits; the session ends with the last.

A terminal pane is in TERM, the default mode (every key typed goes to
its program), or SCROLL (copy mode); the command modes are i3's, under COMMAND: `$mod+r` is RESIZE (`h/j/k/l` resize, Escape leaves),
`$mod+m` MOVE, and a config defines its own. Each pane has its own mode:
leave a pane in RESIZE for another and that one is in its own mode, the
first back in RESIZE when the focus returns. A mode's own keys that move
the focus (TREE's `h`/`l`) take the mode along.

```
bindsym $mod+x mode "layout"
mode "layout" {
    bindsym c layout cards; mode "default"
    bindsym t layout tabbed; mode "default"
    bindsym b exec "make build; make test"; mode "default"
    bindsym Escape mode "default"
}
```

A mode can end by itself and colour the bar: `mode "launch" --timeout
3s --colour #e0a030 {` leaves for the default mode when no key comes for
three seconds, its chip amber meanwhile.

`:timer +10m ./script.sh` counts up to ten minutes, `:timer -10m
./script.sh` down from ten (`1h30m`, `90s`; a number alone is minutes).
It takes the whole screen in big digits, with how far along it is (and
the config's `text` under them, none by default), and
holds every key and click, `$mod`'s too, until it is done; then the line
runs where the focused pane runs (`:!`'s way). `$mod+Ctrl+u` stops it
early, its line not run (`unlock none` in the config takes that away);
so does `imux cmd timer cancel` from outside. Its defaults are the config's:

```
timer {
    duration -25m           # what :timer alone runs
    exec "notify-send 'time is up'"
    unlock $mod+Ctrl+u       # the one key that stops it early (the default); none: no key
    colour #e0a030          # its digits
    text "deep work"        # under them; "" (the default) for none
}
```

Commands chain with `;`, as in i3 (a `;` in double quotes is the
command's own). `exec LINE` runs the line in a pane of its own, as i3's
opens a window. An extension binds keys in a mode of its own with
`keys.bind {keys, command, mode}`, the mode made when there is none.

A config in i3's grammar is read from `$XDG_CONFIG_HOME/imux/config`
(`set $mod Ctrl+a` for a tmux-style prefix; `set $scrollback 5000` for
more than the 2000 lines a terminal keeps by default). imux does not write
one: without it, the defaults apply. A session reads it again when it
changes, or on `:reload`.

## As a service

`imux server -s NAME` runs a session's server in the foreground, for a
service manager. With systemd, `contrib/systemd/imux@.service` is a user
unit for any session (`make systemd` installs it):

```console
$ systemctl --user enable --now imux@work    # session work, started at login
$ loginctl enable-linger "$USER"             # and kept while logged out
$ imux attach -t work
$ journalctl --user -u imux@work             # what its server said
```

Stopping the unit keeps the session's layout, brought back at the next
start; ending the session from inside stops the unit without a restart.

## Kernel and services

A session runs a small kernel (`crates/imux-kernel`) that owns no
feature: it routes messages between the session and its services.
Services subscribe to topics and publish events, provide methods and
call each other's; a method no service provides is the session's own. A
service runs in imux's process or in a process of its own, the same
messages either way; one in imux's process that fails is caught and
started again, waiting longer each time.

The session publishes `session.started`, `session.ending`,
`client.attached`, `client.detached`, `pane.opened`, `pane.closed`,
`pane.focused` and `pane.title` (each only made when someone listens), and
answers `pane.list`, `pane.read`, `pane.type`, `pane.keys`, `pane.open`,
`pane.popup`, `pane.focus`, `pane.close`, `pane.run`, `pane.streams`,
`command.run`, `session.rename`, `session.reload` and `kernel.services`.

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

## DAG orchestration: imux-dag

`imux-dag` (`crates/imux-dag`) runs a DAG of tasks in a session, each in a
pane of its own once the tasks it needs have succeeded: a program outside
imux, a service of its kernel. A plan is TOML:

```toml
[settings]
parallel = 4            # tasks at once
on_failure = "stop"     # or "continue": what does not need a failed task runs
keep = true             # a task's pane stays when it ends: done, or its exit code
layout = "cards"        # the tasks' panes: cards, carousel, tabbed, stacking, splitv, splith
# workspace = 5         # open them there

[task.fetch]
run = "git pull"

[task.build]
run = "cargo build"
needs = ["fetch"]
retry = 1               # once more if it fails
timeout = "10m"         # Ctrl+C past it, the pane closed 5 s later: a failure
cwd = "~/src/app"
env = { RUST_LOG = "info" }

[task.test]
run = "cargo test"
needs = ["build"]
```

```console
$ imux-dag --dry-run plan.toml          # the levels: what can run together
$ imux-dag -t work plan.toml            # run it in session work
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

Tasks joined by pipes start together: each opens at a gate, the pipes
connect, and the gates open once every reader listens, so nothing is
lost. A task piped from `stdout` or `stderr` has them apart (stderr shown
in red in its pane); a task fed by a pipe does not echo its input.

The tasks' panes open beside each other as stacked cards named by their
tasks; a task that fails skips what needs it, and the run exits 1. Each
task's state is published on the kernel as `dag.task` (`running`, `done`,
`failed`, `skipped`), and each task sees `IMUX_DAG_TASK`.
`examples/dag/` has plans to try (`demo.toml`, `pipes.toml`,
`approve.toml`).

As an extension, `imux-dag --serve` runs plans from imux's own command
line: `:dag ~/plans/release.toml`, its outcome on the bar.

```toml
# ~/.config/imux/extensions/dag.toml
description = "Runs plans: :dag PLAN"
command = ["imux-dag", "--serve"]
role = "operator"
```

## Fleet: imux-fleet

`imux-fleet` (`crates/imux-fleet`) brings machines into panes: servers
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
mesh = "laptop"             # a peer in mesh.toml: imux-mesh run reaches it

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

# ~/.config/imux/extensions/fleet.toml
command = ["imux-fleet"]
role = "operator"
```

```console
:fleet run tag:web uptime           # a pane a web node, as cards; bar: fleet run1: 3/3 ok
:fleet run web1,db1 df -h
:fleet open db1                     # a shell there
:fleet attach web1 work             # web1's imux session work, in a pane
$ imux call fleet.result '{"run":"run1"}'
```

Selectors: names (`web1,db1`), tags (`tag:web`, `tag:web+prod` for
every tag), `all`: `:fleet run tag:kube+prod env | grep VERSION` asks
every API pod at once. A command source makes any inventory a fleet, a
cloud's for one:

```sh
#!/bin/sh
# ~/bin/ec2-nodes: running EC2 instances, by their Name tag.
aws ec2 describe-instances --filters Name=instance-state-name,Values=running \
  --query 'Reservations[].Instances[].[Tags[?Key==`Name`]|[0].Value,PrivateIpAddress]' \
  --output text |
  awk '{ printf "{\"node\":\"%s\",\"ssh\":\"ec2-user@%s\",\"tags\":[\"ec2\"]}\n", $1, $2 }'
```
 `fleet.reload` finds the pods and containers
again, and says what a source could not reach.

Plans and agents reach the fleet too (use case U9): an `imux-dag` task
with `node = "web1"` runs there (in its `cwd` there), and
`agent.spawn` / `spawn_agent` with `"node": "web1"` starts the agent CLI
on that server, so an orchestrating agent runs sub-agents across
machines, every one in a pane you watch. (A task's `env` reaches the
local `ssh`, not the server: set what the server needs in its command.) The methods are `fleet.nodes`, `fleet.open`,
`fleet.attach`, `fleet.run`, `fleet.result`, `fleet.reload`; a finished
run is published as `fleet.run.done`.

## Mesh: imux-mesh

Sessions on other machines, reached over libp2p instead of SSH: QUIC (or
TCP with Noise and Yamux), encrypted and authenticated by each node's key.
The design and threat model come first: [docs/mesh.md](docs/mesh.md).
This is its first step: static peers, calls both ways.

```sh
imux-mesh id          # this machine's peer ID (its key made, mode 0600)
```

```toml
# ~/.config/imux/mesh.toml: none, and the mesh is off
listen = ["/ip4/0.0.0.0/udp/4001/quic-v1"]

[peer.laptop]                       # may type here
id = "12D3KooW…"
role = "operator"
addr = ["/ip4/10.0.0.2/udp/4001/quic-v1"]

[peer.ci]                           # an operator, narrowed
id = "12D3KooW…"
role = "operator"
sessions = ["build"]                # an operator in session build only
open = ["make", "cargo"]            # opens panes with these programs only

[peer.dash]                         # watches only (the default role)
id = "12D3KooW…"
rate = 5.0                          # requests a second (default 20)
```

```toml
# ~/.config/imux/extensions/mesh.toml
command = ["imux-mesh"]
role = "admin"
```

Then `imux call mesh.call '{"node":"laptop","method":"pane.list"}'`
calls a method of that node's session. What a peer may do is decided by
the node that owns the panes: a connection from a peer not in its
`mesh.toml` is closed before it says anything; each call is made with
the peer's role (at most the caller's, too), so the session refuses a
viewer's typing just as it refuses a viewer service's; stale (over 30 s)
and replayed requests are refused, each peer held to its rate, and no
node calls a third for a peer. An operator can be narrowed: `sessions`
names where it is one (elsewhere it is a viewer); `open` names the
programs it may open panes with (as written: `make`, not a path, no
`env`), and then it may type only into the panes it opened and do
nothing else an operator may. What a peer types is held to `typing`
bytes a second (default 4096), and the session's bar shows who is
typing where (`⌨ ci → pane 4`). Every request answered is written to
`$XDG_STATE_HOME/imux/mesh/audit.log` and published as `mesh.audit`
(which `imux-store` keeps): who, which method, which pane, how it went,
never what was typed or read. `mesh.peers` lists this node's ID, where
it listens and its peers.

A pane's streams reach across too, as bytes, on libp2p streams of their
own:

```sh
imux-mesh stream laptop -p 3              # what pane 3 there writes, here
imux open -- imux-mesh stream laptop -p 3 # ...in a pane of its own
echo 'make test' | imux-mesh stream ci -p 4 input   # typed into it
imux-mesh stream laptop events            # its title, bell, exit as JSON
```

`output` and `events` are a viewer's; `input` an operator's (a narrowed
one's only into its own panes), held to its `typing` rate.

A command runs on another node as ssh runs one: in a pane of its own
there (you can watch it), its output here, its exit code this one's.
A fleet node with `mesh = "PEER"` is reached this way, so `imux-dag`
tasks and agents run on mesh nodes unchanged.

```sh
imux-mesh run laptop -- make test      # exit code: make's
imux-mesh run --tty laptop -- htop     # stdin too, the terminal raw
```

`:mesh` opens the mesh as a tree, for hundreds of nodes: peers grouped
by their first tag (`tags = ["prod"]` in mesh.toml), each with whether it
is connected and its role here; Enter on a node asks it for its panes,
Enter on a pane watches it here in a pane of its own (`j`/`k` move, `h`
closes, `r` asks again, `q` quits).

Finding peers, beyond fixed addresses: all named by the owner, never
found by strangers.

```toml
bootstrap = ["/dns4/hub.example.com/udp/4001/quic-v1/p2p/12D3KooW…"]  # Kademlia
relays = ["/dns4/relay.example.com/udp/4001/quic-v1/p2p/12D3KooW…"]   # behind NAT
mdns = true                     # allowed peers on the LAN (default off)
relay = true                    # serve as a relay for allowed peers
pnet = "~/.config/imux/mesh/swarm.key"   # imux-mesh pnet-key > it; TCP only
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
imux call mesh.reload                               # mesh.toml read again
```

For many nodes and people, certificates replace the lists: a fleet CA
signs nodes' and people's keys with their roles and limits, and a node
with `[ca] root = "…"` lets in whoever presents a chain up to that root
([docs/pki.md](docs/pki.md)):

```sh
imux-mesh ca init                                   # a root and a CA; prints [ca]
imux-mesh ca sign node web1 --key 12D3KooW… --tags web > web1.chain
imux-mesh ca sign user alice --key ecdsa:… --role operator --open make,cargo
imux-mesh cert show web1.chain
imux-mesh key new alice.key                         # a person's key; prints it
imux-mesh login --user-key alice.key --user-chain alice.chain   # 8 hours here
imux-mesh ca revoke 983d61a5f1d6223b93eaee7a862f258d   # by serial, or peer ID
imux call mesh.revocations "$(jq -Rs '{text: .}' ~/.local/state/imux/mesh/ca/revocations)"
```

Keys can live on a YubiKey instead of in files: `--pkcs11
/usr/lib/libykcs11.so --slot 9c` (the PIN in `IMUX_PKCS11_PIN`) on `ca`,
`key show` and `login`, and the token signs.

The CA's revocation list reaches every node by gossip, taken from anyone
since the CA's signature is what counts; a person revoked takes their
sessions with them.

A revocation ends the peer's access at once (its connections closed)
and for good (kept in `$XDG_STATE_HOME/imux/mesh/revoked`), here and on
every node that lets the revoker publish `revoke`. Nothing heard runs a
command by itself: a session reacts to `mesh.event.*` only as its own
config or extensions say.

## Agents: imux-agents

`imux-agents` (`crates/imux-agents`) runs AI agent CLIs in panes, each in
a git worktree of its own, for you to watch and for another agent to
drive (use case U4). As an extension:

```toml
# ~/.config/imux/extensions/agents.toml
command = ["imux-agents"]
role = "operator"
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
its output and its worktree's changes (status, stat, diff from where it
began).

```toml
# ~/.config/imux/agents.toml (all optional)
max_agents = 4          # at once
time_budget = "30m"     # stopped past it
worktrees = true        # $XDG_STATE_HOME/imux/worktrees/REPO/AGENT, branch imux/agent/AGENT

[profile.claude]        # built in: claude, codex, aider, gemini
command = ["claude", "{prompt}"]
waiting = ["Do you want", "❯ 1."]

[[auto]]                # answered without asking
when = "Trust this folder"
answer = "1"

[[escalate]]            # for a person only (git push and rm -rf by default)
when = "kubectl apply"
```

Token budgets are the agent CLI's own (`args = ["--max-turns", "20"]`);
imux enforces time.

## History: imux-store

`imux-store` (`crates/imux-store`) keeps a session's history in an
embedded SurrealDB (SurrealKV, at `$XDG_STATE_HOME/imux/db`): every event
of plans, agents, the fleet, panes and clients (the history and audit
log), each `imux-dag` run as a graph (its tasks, `needs` and `pipe`
edges, each task's state and exit code), and an archive of what panes
wrote, searchable: every plan task's and agent's pane, any pane asked for
(`store.watch`), within a size cap (`--archive-mb 200`), the oldest
dropped first; and the session's metrics samples, a week of them
(`--metrics-days 7`).

```toml
# ~/.config/imux/extensions/store.toml
command = ["imux-store"]
role = "operator"
```

```console
:history connection refused                 # where it was seen, on the command line
$ imux call store.search '{"text":"FAIL"}'  # archived lines holding it
$ imux call store.runs                      # the plans run, newest first
$ imux call store.run '{"run":"release-1764…"}'   # a run's tasks, needs, pipes, states
$ imux call store.events '{"topic":"agent."}'     # what agents did
$ imux call store.metrics '{"since":"6h"}'       # the session's metrics over time
$ imux call store.query '{"query":"SELECT * FROM dag_task WHERE state = \"failed\""}'
```

`store.query` (SurrealQL) needs an admin. SurrealDB is licensed under the
Business Source License 1.1: `imux-store` carries its terms; imux's core
and other programs do not link it.

## Search by meaning: imux-search

`imux-search` (`crates/imux-search`) finds what panes show by meaning,
not only by their words: "the build failed with a type error" finds
`error[E0308]: mismatched types`, "web server requests" finds an access
log. It keeps vectors, never the text: each pane's screen and
scrollback is cut into chunks where their content says (so a chunk stays
the same as the scrollback moves), each kept in memory as its hash and
embedding; a search reads the panes it found again and shows the lines
as they are now. Output gone from a pane's scrollback, or a pane closed,
is gone from the index. Only panes that wrote since are read again, every
three seconds.

Embeddings come from a small Model2Vec model run on the CPU
(`minishlab/potion-base-8M` by default, fetched once into the Hugging
Face cache; `--model DIR` for a local copy). `--model hash` needs no
model: hashed words, lexical and offline. No output leaves the machine.

```toml
# ~/.config/imux/extensions/search.toml
command = ["imux-search"]
role = "operator"
```

```console
:like the database is down                        # on the command line
$ imux call search.semantic '{"text":"disk full","limit":5}'
$ imux call search.status                         # model, panes, chunks
```

## Streams

Every terminal pane has named streams that programs outside connect to:

| stream      | carries                                                    |
|-------------|------------------------------------------------------------|
| `output`    | what the pane's program writes, raw, as it writes it (read) |
| `input`     | bytes for the program, as if typed (write)                 |
| `events`    | JSON lines: `{"event":"title","title":…}`, `bell`, `exit` (read) |
| any other   | a channel of the pane's own: each program connected to it reads what the others write |
| `stdout`, `stderr` | a split pane's program's stdout and stderr apart (read) |
| `gate`      | a gated pane waits until something is written to it    |

```console
$ imux stream -t dev -p 2 output | tee build.log      # follow a pane's output
$ echo 'make test' | imux stream -t dev -p 2 input     # type into it
$ imux stream -t dev -p 2 events                       # its title, bell, exit
$ imux stream -t dev -p 2 notes                        # a channel: talk to others on it
$ imux streams -t dev -p 2                             # which streams are being read
```

A channel's connection reads until the pane closes, after its own
writing ends; `--send` only writes and ends with its input. A pane opened
with `split` (`pane.open {"split": true}`) runs its program with stdout
and stderr on pipes, both shown in the pane (stderr in red) and each its
own stream; one opened with `gate` starts its program only once its
`gate` stream is written to, so whatever reads its streams connects
first. `hold` keeps a pane when its program ends, showing its exit code.

Any language can connect: open the session's socket (`$IMUX`, or
`$XDG_RUNTIME_DIR/imux/NAME.sock`), send one frame (a byte `1`, the
payload's length as 4 bytes big-endian, then the JSON
`{"Stream":{"pane":2,"name":"output"}}`; `pane` may be `null`, the focused
pane), read the answer frame (a byte `5`, a length, then
`{"Ok":{"pane":2,"terminal":1,"stream":"output"}}` or `{"Err":"why"}`); from
then on the connection is the stream's raw bytes, each way, until either
side closes it or the pane closes. A reader too far behind (4096 chunks)
misses what it was too slow for, and nothing slows the pane.

## Systems

imux runs on Linux, macOS, the BSDs and Windows (10 and later, ConPTY):
CI tests it on Linux, macOS and Windows and builds it for FreeBSD and
NetBSD. A session's socket is a Unix socket; on Windows it is a port on
the loopback, its number and a secret in the socket's file, which only
its owner can read. A pane's working directory is saved from `/proc` on
Linux, from `lsof` (every 30 s at most) on macOS and the BSDs; on Windows
a pane comes back where it started. On Windows the shell is `%COMSPEC%`,
`cmd /C` runs popups, the config is `%APPDATA%\imux\config` and the
saved layouts are in `%LOCALAPPDATA%\imux`.

## Terminals

Each attached terminal gets frames it can show: colours are brought down
to 256 or 16 where it lacks 24-bit colour, and lines drawn in ASCII on a
console without box drawing (the Linux and BSD consoles, a VT100). The
client tells from `COLORTERM`, `TERM` and `TERM_PROGRAM` (kitty, WezTerm,
Alacritty, foot, Ghostty, iTerm2, Konsole and VS Code are 24-bit; Apple's
Terminal 256); `IMUX_COLORS=truecolor|256|16|none` and `IMUX_ASCII=1`
say it outright. Programs inside see `TERM=xterm-256color`, which every
system's terminfo has.

## Performance

`vendor/vt100` patches the terminal emulator so a scrolled line reuses
the row that falls off the scrollback instead of allocating one, and the
server draws at most 60 frames a second however fast output arrives.
Measured against tmux 3.5a, a client attached at 200×50 (`make bench`
runs imux's side, `bench/README.md`):

| output into one pane | imux: wall / server CPU | tmux: wall / server CPU |
|----------------------|-------------------------|-------------------------|
| `seq 1 2000000`      | 2.1 s / 2.3 s           | 1.8 s / 1.5 s           |
| 50 MB of base64      | 1.7 s / 1.8 s           | 2.7 s / 2.1 s           |
| 200k coloured words  | 1.4 s / 0.7 s           | 1.7 s / 0.8 s           |

Idle, a session takes no CPU; 24 panes printing 100 lines a second each
take 14% of a core, and the server answers a client in under 3 ms
meanwhile. A pane's scrollback costs up to 32 bytes a cell (2000 lines of
200 columns: 13 MB).

### Metrics

The server counts what it costs, always and cheaply: frames and the time
each took to draw, how long input waits for the frame that shows it
(p50, p95, max over the last 512), bytes read from programs and sent to
clients, messages handled, its memory and CPU time, and each pane's
bytes and parse time. `session.metrics` answers with them; every ten
seconds they are published as `metrics.sample`, which `imux-store` keeps
for a week.

```console
$ imux call session.metrics
{"fps":31.2,"draw_us":{"count":512,"p50":180,"p95":610,"max":2400},
 "input_to_frame_us":{"count":40,"p50":900,"p95":4100,"max":6200},
 "bytes_in":5231200,"bytes_out":812000,"rss_kb":21400,"cpu_ms":1830,
 "panes":[{"pane":1,"bytes_in":5230000,"parse_us":91000}, …], …}
```

The `metrics` command (debug builds) shows the finer debug book in a
floating pane.

## Scripting (Rune)

A session runs `~/.config/imux/init.rn`, then `~/.config/imux/plugins/*.rn`
by name, as it starts: each script's `pub fn main()`. Scripts are
[Rune](https://rune-rs.github.io). A script that fails does not stop the
session: what went wrong shows on the command line, and in full in the
session's log (`$XDG_RUNTIME_DIR/imux/NAME.log`). See `examples/rune/`.

| function                              | does                                              |
|---------------------------------------|---------------------------------------------------|
| `imux::command(line)`                 | runs one of ctm's commands (`"split v"`, `"workspace 2"`) |
| `imux::open(["htop"])`, `open([])`    | a terminal running a program, or the shell        |
| `imux::send(text)`                    | types into the focused terminal (`"\n"` is Return) |
| `imux::notify(text)`                  | says it on the command line                       |
| `imux::session()`                     | the session's name                                |
| `imux::restored()`                    | whether it came back from a saved layout          |
| `imux::config(line)`                  | a config line, in i3's grammar (while starting)   |
| `imux::bind(keys, \|\| ...)`            | binds keys to a function (while starting)         |
| `imux::define(name, \|args\| ...)`      | a command for the command line: `:name args`      |
| `imux::on(event, \|arg\| ...)`          | `attach`, `detach` (clients left), `focus` (title), `pane-open`, `pane-exit` (program) |
| `imux::on_output(text, \|line, program\| ...)` | a line of any terminal's output holding `text` |
| `imux::pane(#{ name, title, render, key, every })` | a pane of its own: `:open name`     |

Panes a script's `main` opens replace the default shell, so `init.rn`
can lay a session out (guarded by `if !imux::restored()`, so a restored
session keeps its own). A script pane's `render(width, height)` returns
its text; `key(key)` gets each key pressed in it (`"j"`, `"Ctrl+c"`);
`every` redraws it every so many milliseconds. Closures keep state in
objects they capture:

```rust
pub fn main() {
    let state = #{ n: 0 };
    imux::pane(#{
        name: "counter",
        render: |w, h| `count: ${state.n}`,
        key: |key| if key == "j" { state.n += 1 },
    });
    imux::define("run", |args| imux::send(`${args}\n`));
    imux::on_output("FAILED", |line, program| imux::notify(`${program}: ${line}`));
}
```

## Build

```console
$ cargo build --workspace     # toolchain pinned in rust-toolchain.toml
$ cargo test --workspace
```

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option. Unless you explicitly state
otherwise, any contribution intentionally submitted for inclusion in imux,
as defined in the Apache-2.0 license, shall be dual licensed as above,
without any additional terms or conditions.

## AI agents (MCP)

`imux mcp` is a [Model Context Protocol](https://modelcontextprotocol.io)
server on stdin and stdout: an agent starts sessions, reads panes, types
and presses keys, and waits for output, in sessions you can attach to and
watch (`imux attach -t NAME`). For Claude Code, in `.mcp.json`:

```json
{ "mcpServers": { "imux": { "command": "imux", "args": ["mcp"] } } }
```

or `claude mcp add imux -- imux mcp`.

| tool            | what it does                                                     |
|-----------------|------------------------------------------------------------------|
| `list_sessions` | the running sessions                                             |
| `start_session` | start one in the background (`name`, `command`, `cwd`)           |
| `kill_session`  | end one                                                          |
| `list_panes`    | a session's panes: number, workspace, title, focus               |
| `read_pane`     | what a pane shows, as text (`scrollback` lines before it)        |
| `type_text`     | type into a pane's program (`enter` presses Return after)        |
| `press_keys`    | keys by name: `Return`, `Ctrl+c`, `Up`, `F5`, `Alt+b`            |
| `wait_for`      | until a pane shows `text`, or its output settles; then its text  |
| `open_pane`     | a terminal beside the focused pane (`command`, `cwd`)            |
| `focus_pane`, `close_pane` | as named                                              |
| `run_command`   | a line of the command line: `split v`, `layout tabbed`, `workspace 2` |

A pane is named by its number; left out, the focused one. A session left
out is the only one running.

## Docs

The site in `docs/` (GitHub Pages) compares imux with tmux, zellij and GNU
screen side by side: [docs/comparison.md](docs/comparison.md). Extensions'
contracts: [docs/extending.md](docs/extending.md). The libp2p mesh, its
design and threat model before its code: [docs/mesh.md](docs/mesh.md). The fleet's PKI
(certificates from a CA on a YubiKey) is designed in [docs/pki.md](docs/pki.md).

## Development

`make help` lists the tasks: `make check` runs what CI runs (format,
clippy, tests), `make run SESSION=dev` starts a session from a debug
build, `make install` puts a release build in `~/.local/bin`.
`docs/ui-tutorial.rst` builds a small ctm application a step at a time;
`make example NAME=tutorial-1` runs its first step.
