"""Recordings of imux, as asciicasts (asciinema's format), made by driving
a real client inside a detached tmux and reading its screen: scripted, so
they are made again whenever imux changes (`make casts`), never stale.

    python3 docs/casts/record.py BIN_DIR [NAME...]

BIN_DIR holds imux (target/debug). Each scenario writes
docs/casts/NAME.cast, then draws it as docs/casts/NAME.svg (svg.py), the
animated SVG the book and the README show.
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import svg  # noqa: E402

SOURCE = os.path.abspath(sys.argv[1])
# Where imux runs from: a copy under each recording's throwaway home, so
# no path a recording shows (a service's command) is the real checkout's.
BIN = SOURCE
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
COLS, ROWS = 100, 28
# A scenario that needs more room than that: its own size.
SIZES = {"markets": (130, 34), "cluster": (134, 34)}
TMUX = ["tmux", "-L", "imux-cast"]


class Recorder:
    """Reads the client's screen every frame; writes what changed."""

    def __init__(self, name):
        self.name, self.events, self.start, self.last = name, [], time.time(), None
        self.done = threading.Event()
        self.thread = threading.Thread(target=self.run, daemon=True)

    def screen(self):
        out = subprocess.run([*TMUX, "capture-pane", "-p", "-e", "-t", "cast"],
                             capture_output=True, text=True).stdout
        return out.rstrip("\n").replace("\n", "\r\n")

    def run(self):
        while not self.done.is_set():
            shown = self.screen()
            if shown != self.last:
                self.last = shown
                self.events.append([round(time.time() - self.start, 3), "o", "\x1b[H\x1b[2J" + shown])
            time.sleep(0.08)

    def save(self):
        self.done.set()
        self.thread.join()
        cols, rows = SIZES.get(self.name, (COLS, ROWS))
        header = {"version": 2, "width": cols, "height": rows, "title": f"imux: {self.name}",
                  "env": {"TERM": "xterm-256color"}}
        with open(os.path.join(HERE, f"{self.name}.cast"), "w") as cast:
            cast.write(json.dumps(header) + "\n")
            for event in self.events:
                cast.write(json.dumps(event) + "\n")
        print(f"{self.name}.cast: {len(self.events)} frames, {self.events[-1][0]:.1f}s")
        # And drawn: docs/casts/NAME.svg, as the book and the README show it.
        svg.convert(self.name)


def keys(*words, pause=0.6):
    """Keys to the client, as tmux names them (`M-Enter`, `C-c`)."""
    for word in words:
        subprocess.run([*TMUX, "send-keys", "-t", "cast", word], check=True)
        time.sleep(pause)


def type_line(text, pause=1.0, inside=True):
    """A line typed at a human pace, then Enter: inside imux, into the
    focused terminal, INPUT (i) and back to COMMAND ($mod+i)."""
    if inside:
        keys("i", pause=0.1)
    for char in text:
        # tmux reads a lone ; as its own separator.
        sent = r"\;" if char == ";" else char
        subprocess.run([*TMUX, "send-keys", "-t", "cast", "-l", sent], check=True)
        time.sleep(0.04)
    if inside:
        keys("Enter", pause=0.1)
        keys("M-i", pause=pause)   # at once: $mod+i toggles, and a pane
                                   # opened meanwhile would end INPUT itself
    else:
        keys("Enter", pause=pause)


def command(line, pause=1.0):
    """A line of imux's command line, typed after its `:` (COMMAND)."""
    keys(":", pause=0.3)
    for char in line.lstrip(":"):
        subprocess.run([*TMUX, "send-keys", "-t", "cast", "-l", char], check=True)
        time.sleep(0.05)
    keys("Enter", pause=pause)


def type_keys(*words, pause=0.6):
    """Keys for the focused terminal's program: INPUT, them, COMMAND."""
    keys("i", pause=0.1)
    keys(*words, pause=0.1)
    keys("M-i", pause=pause)


def text(chars, each=0.04):
    """Characters typed one by one, nothing after."""
    for char in chars:
        subprocess.run([*TMUX, "send-keys", "-t", "cast", "-l", char], check=True)
        time.sleep(each)


def tour():
    """The README's minute: tiling and naming, layouts, a floating pane,
    a plan of tasks, the scrollback searched, the pane search, the tree
    drawn apart."""
    time.sleep(1.0)
    # Tiling: an editor, then panes beside and below, each named.
    type_line("nvim -R -u NONE -n -c 'syntax on' -c 'set number' examples/dag/demo.toml", 1.5)
    command("label editor", 0.6)
    keys("M-Enter", pause=1.2)
    type_line("grep -n run examples/dag/demo.toml", 1.0)
    command("label search", 0.6)
    keys("s", pause=0.4)          # the next pane opens below
    keys("Enter", pause=1.2)
    type_line("tree -C -L 2 --noreport -I __pycache__ examples | head -18", 1.0)
    command("label files", 1.0)
    # Moving the focus about, vim's keys.
    keys("M-h", "M-l", "M-k", "M-j", pause=0.6)
    # The right column as tabs, then stacked, then split again.
    keys("M-k", pause=0.4)
    command("layout tabbed", 1.6)
    keys("M-j", pause=0.8)
    command("layout stacking", 1.6)
    command("layout splitv", 1.2)
    # A floating pane over the tiling, and back.
    keys("M-Enter", pause=1.2)
    command("floating toggle", 0.8)
    type_line("ls -sh examples/dag", 2.0)   # no -l: it names the user
    command("kill", 0.6)
    keys("y", pause=1.0)          # it asks first
    # A plan of tasks on a workspace of its own: a pane a task.
    command("workspace 2", 0.8)
    type_line("imux dag examples/dag/demo.toml", 8.0)
    command("workspace 1", 1.0)
    # The search pane's scrollback: a search, three lines selected.
    keys("M-l", "M-k", pause=0.5)
    keys("v", pause=0.4)
    keys("Enter", pause=0.6)
    keys("/", pause=0.3)
    text("run", 0.12)
    keys("Enter", pause=0.8)
    keys("n", pause=0.6)
    keys("V", pause=0.3)
    keys("j", "j", pause=0.6)
    keys("q", pause=0.5)          # out of the scrollback: VISUAL
    keys("Escape", pause=0.8)     # COMMAND
    # The pane search over everything on screen.
    keys("/", pause=0.8)
    text("nvim", 0.15)
    time.sleep(1.6)
    keys("Escape", pause=0.8)
    # The tree drawn apart, and back.
    command("explode", 2.4)
    command("implode", 1.5)


def tiling():
    keys("M-Enter", "M-Enter", pause=1.0)
    keys("M-h", pause=0.8)           # the focus left: $mod+h
    type_line("echo three terminals, tiled as i3 tiles windows", 1.2)
    keys("M-w", pause=1.5)       # tabbed
    keys("M-e", pause=1.5)       # split again
    keys("M-2", pause=1.0)       # workspace 2
    keys("M-1", pause=1.5)


def dag():
    type_line("imux dag examples/dag/demo.toml", 10.0)


def streams():
    keys("M-Enter", pause=1.0)
    keys("M-h", pause=0.6)
    # The reader first: pane 2's output, filtered.
    type_line("imux stream -p 2 output | grep --line-buffered 5", 1.0)
    keys("M-l", pause=0.6)         # the focus right: $mod+l
    type_line("for i in $(seq 1 40); do echo line $i; sleep 0.15; done", 7.5)
    keys("M-h", pause=0.6)
    type_keys("C-c", pause=1.0)


def approve():
    type_line("imux dag examples/dag/approve.toml", 3.0)
    type_keys("y", pause=4.0)  # in the pane that asks


def mesh():
    type_line("imux run mesh", 2.0)      # :mesh, the tree
    keys("i", pause=0.3)                 # INPUT: the tree's keys
    keys("j", pause=0.8)                 # down to node b
    keys("Enter", pause=2.0)             # open it: its panes, asked of it
    keys("j", pause=0.8)                 # its counting pane
    keys("Enter", pause=0.3)             # watched here, in a pane of its own
    keys("M-i", pause=5.0)


def free_port():
    import socket
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as udp:
        udp.bind(("127.0.0.1", 0))
        return udp.getsockname()[1]


def mesh_setup(env, work):
    """A second node, b, in a session of its own (no client); a mesh.toml
    each, b allowing this one (a) as an operator."""
    b_env = dict(env, IMUX_DIR=f"{work}/b/run", XDG_STATE_HOME=f"{work}/b/state",
                 XDG_CONFIG_HOME=f"{work}/b/cfg", IMUX_KEYCHAIN_DIR=f"{work}/b/keychain")
    configure(b_env)
    ident = lambda e: subprocess.run([f"{BIN}/imux", "mesh", "id"], env=e, capture_output=True,
                                     text=True, check=True).stdout.strip()
    a_id, b_id = ident(env), ident(b_env)
    a_port, b_port = free_port(), free_port()
    addr = lambda port: f"/ip4/127.0.0.1/udp/{port}/quic-v1"
    for e, port, peer, peer_id, peer_port, role in (
        (env, a_port, "b", b_id, b_port, "viewer"),
        (b_env, b_port, "a", a_id, a_port, "operator"),
    ):
        cfg = f"{e['XDG_CONFIG_HOME']}/imux"
        os.makedirs(f"{cfg}/extensions", exist_ok=True)
        with open(f"{cfg}/extensions/mesh.toml", "w") as manifest:
            manifest.write('autostart = true\n')
        with open(f"{cfg}/mesh.toml", "w") as mesh_toml:
            mesh_toml.write(f'listen = ["{addr(port)}"]\n[peer.{peer}]\nid = "{peer_id}"\n'
                            f'role = "{role}"\naddr = ["{addr(peer_port)}"]\ntags = ["lab"]\n')
    subprocess.run([f"{BIN}/imux", "new", "-s", "b", "-d", "--", "sh", "-c",
                    "i=0; while true; do i=$((i+1)); echo \"b counts $i\"; sleep 1; done"],
                   env=b_env, check=True, cwd=f"{work}/imux")
    return lambda: subprocess.run([f"{BIN}/imux", "kill", "-t", "b"], env=b_env, capture_output=True)


def sessions():
    type_line("imux attach -t demo", 1.5, inside=False)
    type_line("vim -u NONE -n ~/notes.txt", 1.0)   # no swap file
    keys("i", pause=0.1)         # INPUT: the keys are vim's
    keys("i", pause=0.3)         # vim's insert
    for char in "work in progress, kept by the session":
        subprocess.run([*TMUX, "send-keys", "-t", "cast", "-l", char], check=True)
        time.sleep(0.04)
    keys("Escape", pause=0.6)    # vim's, as INPUT hands it Escape
    keys("M-i", pause=0.6)       # back to COMMAND
    keys("M-E", pause=1.5)       # detach ($mod+Shift+e): the session runs on
    type_line("imux ls", 2.0, inside=False)
    type_line("imux attach -t demo", 3.0, inside=False)


def pki():
    type_line("cd ~ && imux mesh ca init | grep root | cut -c1-60", 1.5)
    type_line("imux mesh ca sign node web1 --key $(imux mesh id) --tags web > web1.chain", 1.0)
    type_line("imux mesh cert show web1.chain | grep -E '\"(kind|name|role)\"'", 2.0)
    type_line("imux mesh key new alice.key | cut -c1-40", 1.0)
    type_line("imux mesh ca sign user alice --key $(imux mesh key show alice.key) "
              "--role operator > alice.chain", 1.0)
    type_line("imux mesh login --user-key alice.key --user-chain alice.chain "
              "--out session.chain | cut -c1-30", 3.0)


def extending():
    type_line("python3 examples/extensions/board.py &", 2.5)
    keys("M-Enter", pause=1.5)
    keys("M-Enter", pause=1.5)
    keys("M-h", pause=1.5)


def fleet():
    type_line("imux run 'fleet run tag:lab uptime'", 7.0)


def fleet_setup(env, work):
    """The mesh's two nodes, and a fleet whose nodes are b, over the mesh."""
    cleanup = mesh_setup(env, work)
    cfg = f"{env['XDG_CONFIG_HOME']}/imux"
    with open(f"{cfg}/extensions/fleet.toml", "w") as manifest:
        manifest.write('autostart = true\n')
    with open(f"{cfg}/fleet.toml", "w") as inventory:
        inventory.write('[node.lab1]\nmesh = "b"\ntags = ["lab"]\n'
                        '[node.lab2]\nmesh = "b"\ntags = ["lab"]\n')
    return cleanup


STAND_IN = """#!/bin/sh
# A stand-in agent CLI, so the recording runs unattended: it says what it
# would do, asks as an agent CLI asks, and acts on the answer.
echo "stand-in agent: $1"
sleep 1; echo "reading src/parser.rs"; sleep 1
case "$1" in
  *ship*) question="Run git push origin main?" ;;
  *) question="Apply the edit to src/parser.rs?" ;;
esac
printf '%s\\n> 1. Yes\\n  2. No\\n' "$question"
read -r answer
echo "answer $answer: done"
sleep 2
"""


def agents():
    def call(line, pause):
        type_line(line, pause)
        # A new agent's pane takes the focus: back to the shell, at the left.
        keys("M-h", "M-h", pause=0.4)
    call("imux call agent.spawn '{\"cli\":\"stand-in\",\"name\":\"refactor\",\"prompt\":\"rename the parser\"}'", 1.0)
    call("imux call agent.spawn '{\"cli\":\"stand-in\",\"name\":\"release\",\"prompt\":\"ship it\"}'", 4.0)
    call("imux call agent.answer '{\"agent\":\"refactor\",\"text\":\"1\"}'", 3.0)
    call("imux call agent.answer '{\"agent\":\"release\",\"text\":\"1\"}'", 3.0)


def agents_setup(env, work):
    """imux agents, with a stand-in agent CLI as its profile."""
    cfg = f"{env['XDG_CONFIG_HOME']}/imux"
    os.makedirs(f"{cfg}/extensions", exist_ok=True)
    stand_in = os.path.join(work, "stand-in")
    with open(stand_in, "w") as script:
        script.write(STAND_IN)
    os.chmod(stand_in, 0o755)
    with open(f"{cfg}/extensions/agents.toml", "w") as manifest:
        manifest.write('autostart = true\n')
    with open(f"{cfg}/agents.toml", "w") as settings:
        settings.write(f'worktrees = false\n[profile.stand-in]\ncommand = ["{stand_in}", "{{prompt}}"]\n'
                       'waiting = ["> 1. Yes"]\n')
    return None


def services():
    keys("M-Enter", pause=1.0)          # a pane opened: the plugin hears it
    type_line("imux call panelog.count", 1.5)
    type_line("imux fleet status", 1.5)
    command(":services", 2.5)            # its chips, bars and measurements
    for _ in range(3):
        keys("Up", pause=1.2)            # each service's own (rows run up)
    keys("Enter", pause=3.0)             # dag started here: its chip turns green
    keys("Up", pause=1.5)
    keys("Escape", pause=1.0)


def services_setup(env, work):
    """A Rune plugin's service, and the fleet switched on."""
    cfg = f"{env['XDG_CONFIG_HOME']}/imux"
    os.makedirs(f"{cfg}/plugins", exist_ok=True)
    shutil.copy(os.path.join(ROOT, "examples/rune/plugins/panelog.rn"), f"{cfg}/plugins/")
    os.makedirs(f"{cfg}/extensions", exist_ok=True)
    with open(f"{cfg}/extensions/fleet.toml", "w") as manifest:
        manifest.write('autostart = true\n')
    return None


def join():
    type_line("imux mesh start", 1.5)
    type_line("imux mesh pnet-key > net.key", 1.0)
    type_line("imux mesh join --pnet-key net.key --listen /ip4/127.0.0.1/tcp/0", 2.5)
    type_line("imux mesh config show", 2.0)
    type_line("cd $XDG_STATE_HOME/imux/mesh && stat -c '%A %n' * && cd -", 2.0)
    type_line("imux mesh leave", 2.0)
    type_line("imux mesh config show", 2.5)


def mcp():
    type_line("examples/mcp/ask.py --list | head -14", 3.0)
    # In a pane of its own: the agent's command beside the person's shell.
    type_line("clear; examples/mcp/ask.py run_shell_command "
              "'{\"command\": \"ls examples; false\", \"new_pane\": true}'", 4.0)
    keys("M-h", pause=0.8)
    keys("M-f", pause=0.8)               # full screen: room to read
    type_line("clear; examples/mcp/ask.py --short session_overview", 5.0)


def actions():
    command(":monitor", 1.0)             # the monitor: progress, top right
    keys(":", pause=0.3)
    for char in "trigger ":
        subprocess.run([*TMUX, "send-keys", "-t", "cast", "-l", char], check=True)
        time.sleep(0.05)
    keys("Tab", pause=1.5)               # the actions' names
    keys("Escape", pause=0.8)
    command(":trigger greet name=Ada times=2", 3.5)
    type_line("clear; imux call action.list | grep -o '\"name\":\"[a-z]*\"'", 2.5)
    # deploy.py, a Python program beside the session: the action streamed
    # into its stdin, its progress and a `deployed` action back.
    type_line("imux trigger deploy env=staging", 5.0)
    command(":services", 2.5)            # the program, among the services
    keys("Escape", pause=1.0)


def actions_setup(env, work):
    """The example plugins: greet, and deploy with its Python program."""
    plugins = f"{env['XDG_CONFIG_HOME']}/imux/plugins"
    os.makedirs(plugins, exist_ok=True)
    for name in ("actions.rn", "deploy.rn", "deploy.py"):
        shutil.copy(os.path.join(ROOT, "examples/rune/plugins", name), plugins)
    return None


def markets():
    """Six tables of a made-up market on two workspaces, one FDC3 channel
    between them: a row picked in one moves the cursor of every other to
    the same instrument's row, on the workspace not showing too."""
    time.sleep(3.0)                      # prices tick: ▲ green, ▼ red, flashing
    keys("i", pause=0.4)                 # INPUT: the Equities table's keys
    keys("j", "j", pause=0.5)
    keys("Enter", pause=3.0)             # MSFT: the book turns, the trades go to it
    keys("M-2", pause=4.0)               # positions, fundamentals, news: on MSFT
    keys("M-1", pause=1.0)               # back: COMMAND, the equities focused
    keys("i", pause=0.4)
    keys("j", pause=0.5)
    keys("Enter", pause=3.0)             # NVDA
    keys("M-2", pause=4.0)
    keys("M-j", pause=0.6)               # the news, newest first
    keys("i", pause=0.4)
    keys("j", "j", "j", pause=0.6)       # a headline
    keys("Enter", pause=3.0)             # its company, picked from the news
    keys("M-1", pause=4.5)               # the equities, the book, the trades: on it


def markets_ready(env, work):
    """The desk, laid out before the recording starts, filled by
    examples/market/market.py: Equities over the order book and the trades
    on workspace 1; positions and fundamentals over the news on 2."""
    def call(method, args):
        out = subprocess.run([f"{BIN}/imux", "call", method, json.dumps(args)],
                             env=dict(env, IMUX_SESSION="demo"), capture_output=True, text=True,
                             check=True).stdout
        return json.loads(out) if out.strip() else {}
    run = lambda line: call("command.run", {"line": line})
    table = lambda name, kind="table": call("pane.open", {"kind": kind, "name": name})["pane"]

    def split(pane, way, name):
        """Table `name` opened `way` (h beside, v below) of `pane`."""
        call("pane.focus", {"pane": pane})
        run(f"split {way}")
        return table(name)

    def first(name):
        """Table `name` in place of the workspace's shell."""
        shell = next(pane["pane"] for pane in call("pane.list", {})
                     if pane["focused"])
        opened = table(name)
        call("pane.close", {"pane": shell})
        return opened

    quotes = first("quotes")
    book = split(quotes, "v", "book")
    trades = split(book, "h", "trades")
    run("workspace 2")
    positions = first("positions")
    news = split(positions, "v", "news")
    fundamentals = split(positions, "h", "fundamentals")
    run("workspace 1")
    call("pane.focus", {"pane": quotes})
    panes = {"quotes": quotes, "book": book, "trades": trades, "positions": positions,
             "news": news, "fundamentals": fundamentals}
    source = subprocess.Popen([sys.executable, f"{work}/imux/examples/market/market.py",
                               *(f"{name}={pane}" for name, pane in panes.items())],
                              env=dict(env, IMUX_SESSION="demo"), stdout=subprocess.DEVNULL,
                              stderr=subprocess.DEVNULL, cwd=f"{work}/imux")
    time.sleep(2.0)
    # The blotter and the news, newest first, as a desk has them.
    for pane, column in ((trades, "id"), (news, "time")):
        for _ in range(2):              # up, then down
            call("pane.run", {"pane": pane, "line": f"sort {column}"})
    time.sleep(0.5)
    return source.terminate


def cluster():
    """Three imux sessions in containers, joined over the mesh to the
    session here: the tree of nodes and their panes, what they publish
    heard here, a command run in each, a node stopped and started again."""
    # Top left: what the nodes publish on crew.*, as it comes.
    type_line("imux sub --topic 'crew.*'", 1.0)
    # Right: the mesh's tree, the nodes and the panes in one of them.
    command("mesh", 2.5)
    keys("i", pause=0.4)
    keys("j", pause=0.6)                 # down to node1
    keys("Enter", pause=2.5)             # opened: its panes, asked of it
    keys("M-i", pause=0.5)
    # Below the subscriber: a shell.
    keys("M-h", pause=0.5)
    keys("s", pause=0.4)                 # the next pane opens below
    keys("M-Enter", pause=1.2)
    type_line("docker compose ps --format '{{.Name}}  {{.Status}}'", 2.0)
    # Each node says something; the host hears it over its channel.
    type_line("for n in 1 2 3; do docker compose exec node$n imux pub -t node$n crew.hello \"node$n here\"; done", 4.0)
    # A command in each node, run from here over the mesh.
    type_line("for n in 1 2 3; do examples/cluster/cluster.sh run node$n uname -n; done", 4.0)
    # A node stopped: the tree shows it gone; started: back.
    type_line("docker compose stop node2", 5.0)
    type_line("docker compose start node2", 13.0)


def cluster_setup(env, work):
    """The cluster up (examples/cluster/cluster.sh, three nodes, this
    recording's imux), its host session the one recorded."""
    cluster = os.path.join(work, "cluster")
    env.update(CLUSTER=cluster, CLUSTER_BIN=BIN, COMPOSE_PROJECT_NAME="imux-cluster",
               COMPOSE_FILE=os.path.join(cluster, "compose.yaml"))
    script = os.path.join(work, "imux/examples/cluster/cluster.sh")
    up = subprocess.run([script, "up", "3"], env=env, cwd=os.path.join(work, "imux"),
                        capture_output=True, text=True)
    if up.returncode != 0:
        subprocess.run([script, "down"], env=env, capture_output=True)
        sys.exit(f"cluster.sh up: {up.stdout}{up.stderr}")
    # The host's session has a config folder of the cluster's own.
    host = os.path.join(cluster, "host/config")
    configure(dict(env, XDG_CONFIG_HOME=host))
    subprocess.run([f"{BIN}/imux", "reload", "-t", "cluster"], env=dict(env, XDG_CONFIG_HOME=host), check=True)
    return lambda: subprocess.run([script, "down"], env=env, capture_output=True)


# Scenarios that start at a shell, outside imux, to attach themselves.
FROM_A_SHELL = {"sessions"}

SCENARIOS = {"sessions": sessions, "tiling": tiling, "dag": dag, "streams": streams, "approve": approve, "mesh": mesh,
             "pki": pki, "extending": extending, "fleet": fleet, "agents": agents,
             "services": services, "join": join, "mcp": mcp,
             "actions": actions, "markets": markets, "tour": tour, "cluster": cluster}
# Set up in the running session, before the recording starts; what they
# return is called when it ends.
READY = {"markets": markets_ready}
# Recorded only when named: containers to start, too much for `make casts`.
NAMED_ONLY = {"cluster"}
# The session a scenario's client attaches to, when not `demo`.
ATTACH = {"cluster": "cluster"}
SETUPS = {"cluster": cluster_setup, "mesh": mesh_setup, "fleet": fleet_setup, "agents": agents_setup, "services": services_setup,
          "actions": actions_setup}


def configure(env):
    """The config the scenarios are written for: i3's keys (COMMAND first,
    not imux's simple ones), the dag on, terminals narrower than 40 cells."""
    os.makedirs(f"{env['XDG_CONFIG_HOME']}/imux", exist_ok=True)
    with open(f"{env['XDG_CONFIG_HOME']}/imux/config", "w") as config:
        config.write('keys i3\nservice dag on\npane "terminal" {\n    min_width 5\n}\n')


def record(name):
    global BIN
    work = tempfile.mkdtemp(prefix="imux-cast-")
    BIN = os.path.join(work, "bin")
    os.makedirs(BIN)
    shutil.copy2(os.path.join(SOURCE, "imux"), BIN)
    # Every pane's shell: bash, no rc files, a bare prompt (no user or host).
    # Named bash, and bash itself: imux hooks a shell by its name, and its
    # hook (an exported function) would be dropped by a /bin/sh between.
    os.makedirs(os.path.join(work, "sh"))
    shell = os.path.join(work, "sh", "bash")
    with open(shell, "w") as script:
        script.write("#!/bin/bash\nPS1='$ ' exec bash --norc --noprofile -i\n")
    os.chmod(shell, 0o755)
    env = dict(os.environ, IMUX_DIR=f"{work}/run", XDG_STATE_HOME=f"{work}/state",
               XDG_CONFIG_HOME=f"{work}/cfg", PATH=f"{BIN}:{os.environ['PATH']}",
               PS1="$ ", HOME=work, TERM="xterm-256color",
               IMUX_KEYCHAIN_DIR=f"{work}/keychain", SHELL=shell, USER="demo", LOGNAME="demo")
    configure(env)
    # The sessions start in a copy of the examples under the throwaway
    # home: the status line shows `~/imux`, never the real checkout's path.
    project = os.path.join(work, "imux")
    shutil.copytree(os.path.join(ROOT, "examples"), os.path.join(project, "examples"))
    for var in ("IMUX", "IMUX_SESSION"):
        env.pop(var, None)
    subprocess.run([*TMUX, "kill-server"], stderr=subprocess.DEVNULL)
    cleanup = ready = None
    try:
        if name in SETUPS:
            cleanup = SETUPS[name](env, work)
        subprocess.run([f"{BIN}/imux", "new", "-s", "demo", "-d"], env=env, check=True, cwd=project)
        subprocess.run([*TMUX, "new-session", "-d", "-s", "cast", "-x", str(SIZES.get(name, (COLS, ROWS))[0]),
                        "-y", str(SIZES.get(name, (COLS, ROWS))[1]),
                        shell if name in FROM_A_SHELL else f"{BIN}/imux attach -t {ATTACH.get(name, 'demo')}"],
                       env=dict(env, SHELL="/bin/sh"), check=True, cwd=env["HOME"])
        time.sleep(1.5)
        if name in READY:
            ready = READY[name](env, work)
        recorder = Recorder(name)
        recorder.thread.start()
        time.sleep(0.8)
        SCENARIOS[name]()
        recorder.save()
    finally:
        if ready:
            ready()
        if cleanup:
            cleanup()
        subprocess.run([f"{BIN}/imux", "kill", "-t", "demo"], env=env, capture_output=True)
        subprocess.run([*TMUX, "kill-server"], stderr=subprocess.DEVNULL)
        shutil.rmtree(work, ignore_errors=True)


for name in sys.argv[2:] or [name for name in SCENARIOS if name not in NAMED_ONLY]:
    record(name)
