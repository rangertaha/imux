"""Recordings of imux, as asciicasts (asciinema's format), made by driving
a real client inside a detached tmux and reading its screen: scripted, so
they are made again whenever imux changes (`make casts`), never stale.

    python3 docs/casts/record.py BIN_DIR [NAME...]

BIN_DIR holds imux (target/debug). Each scenario writes
docs/casts/NAME.cast; the site plays them with asciinema-player.
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time

SOURCE = os.path.abspath(sys.argv[1])
# Where imux runs from: a copy under each recording's throwaway home, so
# no path a recording shows (a service's command) is the real checkout's.
BIN = SOURCE
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
COLS, ROWS = 100, 28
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
        header = {"version": 2, "width": COLS, "height": ROWS, "title": f"imux: {self.name}",
                  "env": {"TERM": "xterm-256color"}}
        with open(os.path.join(HERE, f"{self.name}.cast"), "w") as cast:
            cast.write(json.dumps(header) + "\n")
            for event in self.events:
                cast.write(json.dumps(event) + "\n")
        print(f"{self.name}.cast: {len(self.events)} frames, {self.events[-1][0]:.1f}s")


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
                 XDG_CONFIG_HOME=f"{work}/b/cfg")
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


# Scenarios that start at a shell, outside imux, to attach themselves.
FROM_A_SHELL = {"sessions"}

SCENARIOS = {"sessions": sessions, "tiling": tiling, "dag": dag, "streams": streams, "approve": approve, "mesh": mesh,
             "pki": pki, "extending": extending, "fleet": fleet, "agents": agents,
             "services": services, "join": join, "mcp": mcp,
             "actions": actions}
SETUPS = {"mesh": mesh_setup, "fleet": fleet_setup, "agents": agents_setup, "services": services_setup,
          "actions": actions_setup}


def record(name):
    global BIN
    work = tempfile.mkdtemp(prefix="imux-cast-")
    BIN = os.path.join(work, "bin")
    os.makedirs(BIN)
    shutil.copy2(os.path.join(SOURCE, "imux"), BIN)
    # Every pane's shell: bash, no rc files, a bare prompt (no user or host).
    shell = os.path.join(work, "shell")
    with open(shell, "w") as script:
        script.write("#!/bin/sh\nPS1='$ ' exec bash --norc --noprofile -i\n")
    os.chmod(shell, 0o755)
    env = dict(os.environ, IMUX_DIR=f"{work}/run", XDG_STATE_HOME=f"{work}/state",
               XDG_CONFIG_HOME=f"{work}/cfg", PATH=f"{BIN}:{os.environ['PATH']}",
               PS1="$ ", HOME=work, TERM="xterm-256color",
               SHELL=shell, USER="demo", LOGNAME="demo")
    # The sessions start in a copy of the examples under the throwaway
    # home: the status line shows `~/imux`, never the real checkout's path.
    project = os.path.join(work, "imux")
    shutil.copytree(os.path.join(ROOT, "examples"), os.path.join(project, "examples"))
    for var in ("IMUX", "IMUX_SESSION"):
        env.pop(var, None)
    subprocess.run([*TMUX, "kill-server"], stderr=subprocess.DEVNULL)
    cleanup = None
    try:
        if name in SETUPS:
            cleanup = SETUPS[name](env, work)
        subprocess.run([f"{BIN}/imux", "new", "-s", "demo", "-d"], env=env, check=True, cwd=project)
        subprocess.run([*TMUX, "new-session", "-d", "-s", "cast", "-x", str(COLS), "-y", str(ROWS),
                        shell if name in FROM_A_SHELL else f"{BIN}/imux attach -t demo"],
                       env=dict(env, SHELL="/bin/sh"), check=True, cwd=env["HOME"])
        time.sleep(1.5)
        recorder = Recorder(name)
        recorder.thread.start()
        time.sleep(0.8)
        SCENARIOS[name]()
        recorder.save()
    finally:
        if cleanup:
            cleanup()
        subprocess.run([f"{BIN}/imux", "kill", "-t", "demo"], env=env, capture_output=True)
        subprocess.run([*TMUX, "kill-server"], stderr=subprocess.DEVNULL)
        shutil.rmtree(work, ignore_errors=True)


for name in sys.argv[2:] or SCENARIOS:
    record(name)
