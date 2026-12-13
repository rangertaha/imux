"""A walk through imux, live: one session, many panes, every part shown
in turn while you watch (`make demo`).

    python3 contrib/demo/demo.py BIN_DIR

BIN_DIR holds imux (target/debug). The session is a throwaway one (its
own IMUX_DIR, config and state under a temporary folder), so your own
sessions, config and store are never touched. It runs a real client in
a private tmux server, with tmux's prefix and status line off, and your
terminal is attached to it: keys are pressed as a person presses them,
and what the keys cannot reach is asked of the session (`imux call`).

When the walk is done the session stays: look around. $mod+Shift+e
(Alt+Shift+e) detaches, which ends the demo and removes everything it
made. Ctrl+c in the terminal you started it from does too.

Environment:
    DEMO_PACE=0.5      faster (seconds scale; 2 is slower)
    DEMO_ONLY=tiling,kinds   only these chapters (see CHAPTERS)
    DEMO_HEADLESS=DIR  no terminal attached: each step's screen saved
                       in DIR as NN-step.txt (a check that it all runs)
"""

import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

SOURCE = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else "target/debug")
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
PACE = float(os.environ.get("DEMO_PACE", "1"))
ONLY = [name for name in os.environ.get("DEMO_ONLY", "").split(",") if name]
HEADLESS = os.environ.get("DEMO_HEADLESS")
SESSION = "demo"
TMUX = ["tmux", "-L", f"imux-demo-{os.getpid()}"]

WORK = tempfile.mkdtemp(prefix="imux-demo-")
ENV = dict(os.environ)
for var in ("IMUX", "IMUX_SESSION", "TMUX", "TMUX_PANE"):
    ENV.pop(var, None)
ENV.update(IMUX_DIR=f"{WORK}/run", XDG_STATE_HOME=f"{WORK}/state",
           XDG_CONFIG_HOME=f"{WORK}/cfg", IMUX_DIE_WITH=str(os.getpid()),
           TERM="xterm-256color")
IMUX = os.path.join(SOURCE, "imux")
STOP = threading.Event()
STEP = [0]


class Stopped(Exception):
    """The person detached: the walk ends where it is."""


# ---------------------------------------------------------------- helpers

def wait(seconds):
    if STOP.wait(seconds * PACE):
        raise Stopped


def call(method, params=None):
    """A method of the session's API: its answer, or None if refused."""
    out = subprocess.run([IMUX, "call", "-t", SESSION, method, json.dumps(params or {})],
                         env=ENV, capture_output=True, text=True)
    if out.returncode != 0:
        say_aside(f"{method}: {out.stderr.strip()[:200]}")
        return None
    try:
        return json.loads(out.stdout or "null")
    except json.JSONDecodeError:
        return None


def run(line, pause=1.0):
    """A line of the command line, run by the session."""
    call("command.run", {"line": line})
    wait(pause)


def keys(*names, pause=0.7):
    """Keys pressed in the client, as tmux names them (M-Enter, C-c)."""
    for name in names:
        if STOP.is_set():
            raise Stopped
        subprocess.run([*TMUX, "send-keys", "-t", "demo", name], check=False)
        wait(pause)


def typed(text, pause=0.8, enter=True):
    """Text typed at a person's pace, into whatever takes keys now."""
    for char in text:
        if STOP.is_set():
            raise Stopped
        sent = r"\;" if char == ";" else char
        subprocess.run([*TMUX, "send-keys", "-t", "demo", "-l", sent], check=False)
        time.sleep(0.035 * PACE)
    if enter:
        keys("Enter", pause=0.1)
    wait(pause)


def shell(text, pause=1.2):
    """A line run in the focused terminal: INPUT, typed, back to COMMAND."""
    keys("i", pause=0.15)
    typed(text, pause=0.15)
    keys("M-i", pause=pause)


def command_line(line, pause=1.2):
    """A command typed on imux's own command line, after `:`."""
    keys(":", pause=0.3)
    typed(line, pause=pause)


def focused():
    panes = call("pane.list") or []
    return next((pane["pane"] for pane in panes if pane.get("focused")), None)


def opened(command, name=None, split=None, pause=0.6, **more):
    """A terminal running `command` beside the focused pane: its number."""
    if split:
        run(f"split {split}", 0.1)
    params = {"command": ["sh", "-c", command], **more}
    if name:
        params["name"] = name
    answer = call("pane.open", params)
    wait(pause)
    return answer.get("pane") if isinstance(answer, dict) else None


def say_aside(text):
    with open(os.path.join(WORK, "demo.log"), "a") as log:
        log.write(text + "\n")


def step(text, chapter=None):
    """What is shown now: on the bar, at its right end, and saved."""
    STEP[0] += 1
    shown = f"▶ {chapter} · {text}" if chapter else f"▶ {text}"
    call("command.run", {"line": f"notify info {shown}"})
    say_aside(shown)
    if HEADLESS:
        snap(text)


def snap(label):
    time.sleep(0.4)
    screen = subprocess.run([*TMUX, "capture-pane", "-p", "-t", "demo"],
                            capture_output=True, text=True).stdout
    safe = "".join(c if c.isalnum() else "-" for c in label.lower())[:40]
    with open(os.path.join(HEADLESS, f"{STEP[0]:03d}-{safe}.txt"), "w") as out:
        out.write(screen)


# ------------------------------------------------------------- workspaces

# A workspace's layout as a tree: a command (a terminal running it, its
# label the command's first word), (label, command), a pane of another
# kind ({"kind": ...}), or (layout, [children]). Each root has at least six children, the
# top-level containers; some reach five containers down.
def ticker(name, every):
    return name, f"while :; do printf '%s  {name}\\n' \"$(date +%T)\"; sleep {every}; done"


def progress(name, speed):
    return name, (f"while :; do for p in $(seq 0 4 100); do printf '\\033]9;4;1;%d\\007{name} %d%%\\n' $p $p; "
            f"sleep {speed}; done; printf '\\033]9;4;0;0\\007{name} done\\n'; sleep 2; done")


def flood(name, every):
    return name, (f"i=0; while :; do i=$((i+1)); printf '\\033[3%dm{name} %05d\\033[0m %s\\n' $((i%7+1)) $i "
            f"\"$(head -c 18 /dev/urandom | base64)\"; sleep {every}; done")


def failing(name, every):
    return name, (f"while :; do echo '{name}: trying'; ls /no/such/{name} 2>&1; "
            f"printf '\\033[31mexit %d\\033[0m\\n' 2; sleep {every}; done")


HEADLINES = ("while :; do for h in 'Fed holds rates' 'Chipmakers rally' 'Oil slips' "
             "'Yen weakens' 'Bitcoin tops resistance' 'Earnings beat' 'Bond yields climb'; do "
             "printf '%s  %s\\n' \"$(date +%T)\" \"$h\"; sleep 3; done; done")

PS = "watch -n 1 'ps -eo pid,pcpu,rss,comm --sort=-pcpu | head -20'"

def clock(zone, place):
    """A clock's command: the time in `zone`, said each second."""
    return f"while :; do printf '\\033[H\\033[2J%s  %s' '{place}' \"$(TZ={zone} date +%T)\"; sleep 1; done"


WORKSPACES = {
    2: ("system", ("splith", [
        ("top", "top -d 1"),
        ("splitv", [("vmstat", "vmstat 1"), ("memory", "watch -n 2 free -h")]),
        ("ps", PS),
        ("tabbed", [("disks", "watch -n 5 df -h"), ("uptime", "watch -n 2 uptime"), ("load", "watch -n 3 'cat /proc/loadavg'")]),
        ("processes", "watch -n 2 'ls -l /proc | wc -l'"),
        ("splitv", [ticker("heartbeat", 1), ("meminfo", "watch -n 1 'cat /proc/meminfo | head -12'")]),
    ])),
    3: ("logs", ("splith", [
        flood("api", 0.3),
        ("splitv", [flood("db", 0.5), flood("cache", 0.7)]),
        flood("web", 0.2),
        ("stacking", [flood("queue", 0.4), flood("mail", 1.1), flood("cron", 2)]),
        flood("auth", 0.9),
        ("splitv", [flood("edge", 0.6), ("splith", [flood("lb1", 1), flood("lb2", 1.3)])]),
    ])),
    4: ("builds", ("splith", [
        progress("compile", 0.15),
        ("splitv", [progress("test", 0.25), progress("lint", 0.1)]),
        progress("docs", 0.4),
        ("tabbed", [progress("arm64", 0.2), progress("x86_64", 0.3)]),
        progress("package", 0.5),
        ("splitv", [progress("upload", 0.35), progress("sign", 0.6)]),
    ])),
    # Five containers down, under the sixth: tabs and stacks take no
    # width of their own, so the deepest panes still have room.
    5: ("nesting", ("splith", [
        ticker("level 1, a", 1),
        ("splitv", [ticker("level 2, b", 1), ticker("level 2, c", 2)]),
        ticker("level 1, d", 1.5),
        ("tabbed", [ticker("level 2, e", 1), ticker("level 2, f", 1)]),
        ticker("level 1, g", 2),
        ("splitv", [
            ticker("level 2, h", 1),
            ("tabbed", [
                ticker("level 3, i", 1),
                ("splith", [
                    ticker("level 4, j", 1),
                    ("stacking", [
                        ticker("level 5, k", 1),
                        ("splitv", [ticker("level 6, l", 1), ticker("level 6, m", 1.5)]),
                    ]),
                ]),
            ]),
        ]),
    ])),
    6: ("errors", ("splith", [
        failing("deploy", 3),
        ("splitv", [failing("backup", 4), failing("sync", 5)]),
        failing("migrate", 6),
        ("tabbed", [failing("probe", 2), failing("vpn", 7)]),
        ("missing", "ls /etc/nothing-here; false"),
        ("splitv", [("exit 3", "sh -c 'exit 3'"), failing("dns", 5)]),
    ])),
    7: ("documents", ("splith", [
        ("services", "less /etc/services"),
        ("usr/bin", "ls -la --color=always /usr/bin | less -R"),
        ("passwd", "less /etc/passwd"),
        ("stacking", [("protocols", "less /etc/protocols"), ("hosts", "less /etc/hosts")]),
        ("environment", "env | sort | less"),
        ("splitv", [("os-release", "less /etc/os-release"), ("tabbed", [("shells", "less /etc/shells"), ("fstab", "less /etc/fstab")])]),
    ])),
    8: ("kinds", ("splith", [
        {"kind": "iterm"},
        ("splitv", [{"kind": "iterm"}, ticker("beside an iterm", 2)]),
        {"kind": "chat"},
        ("tabbed", [flood("in a tab", 1), ticker("another tab", 1)]),
        ("uname", "uname -a; echo; ls --color=always /"),
        ("splitv", [ticker("bottom", 3), ("shell", "echo a plain shell")]),
    ])),
    9: ("pipelines", ("splith", [
        ("pipeline", "echo the pipeline runs here; echo"),
        ("splitv", [progress("stage 1", 0.2), progress("stage 2", 0.3)]),
        flood("events", 0.5),
        ("tabbed", [progress("fan-out a", 0.2), progress("fan-out b", 0.25)]),
        ticker("scheduler", 2),
        ("splitv", [progress("collect", 0.4), flood("results", 1)]),
    ])),
    # A market, made up: examples/market/market.py fills the tables
    # (`{"market": NAME}`), one price model behind them all.
    10: ("markets", ("splitv", [
        {"market": "quotes"},
        ("splith", [{"market": "book"}, {"market": "positions"}]),
        {"market": "trades"},
        ("splith", [{"market": "chart"}, {"market": "ladder"},
                    ("tabbed", [{"market": "crypto"}, {"market": "fx"}])]),
        ("splith", [
            ("New York", clock("America/New_York", "New York")),
            ("London", clock("Europe/London", "London")),
            ("tabbed", [("Tokyo", clock("Asia/Tokyo", "Tokyo")),
                        ("Sydney", clock("Australia/Sydney", "Sydney"))]),
        ]),
        ("headlines", HEADLINES),
    ])),
}


# The market's tables, by name: their panes, for market.py.
MARKET = {}
SOURCES = []


def start_market():
    """examples/market/market.py filling the tables built."""
    if not MARKET:
        return
    tables = [f"{name}={pane}" for name, pane in MARKET.items() if pane]
    log = open(os.path.join(WORK, "market.log"), "w")
    SOURCES.append(subprocess.Popen([sys.executable, os.path.join(ROOT, "examples/market/market.py"), *tables],
                                    env=dict(ENV, IMUX_SESSION=SESSION), stdout=log, stderr=log,
                                    cwd=ROOT))


def plain(beside):
    """A terminal opened after `beside`, in its container: its number."""
    answer = call("pane.open", {"beside": beside, "room": "tabs"})
    return answer.get("pane") if isinstance(answer, dict) else None


def build(node, pane, root=False):
    """`node` laid out where `pane` is: the pane takes its first leaf.
    At the `root`, the pane is the workspace's only one, and its layout
    is the workspace's own (not a container made in the pane's place)."""
    if isinstance(node, dict):  # a pane of another kind, in place of this one
        market = node.get("market")
        # The chart and the ladder are panes of their own kinds; the
        # rest are tables.
        kinds = {"chart": "candles", "ladder": "ladder"}
        kind = {"kind": kinds.get(market, "table"), "name": market} if market else node
        answer = call("pane.open", {"beside": pane, "room": "tabs", **kind})
        if isinstance(answer, dict):
            call("pane.close", {"pane": pane})
            if market:
                MARKET[market] = answer.get("pane")
            return answer.get("pane")
        return pane
    if isinstance(node, str):
        node = (node.split()[0].split("=")[-1], node)
    if isinstance(node[1], str):
        label, command = node
        call("pane.focus", {"pane": pane})
        call("command.run", {"line": f"label {label}"})
        call("pane.type", {"pane": pane, "text": f"clear; {command}\n"})
        return pane
    layout, children = node
    if not root:
        call("pane.layout", {"pane": pane, "layout": layout})
    panes = [pane]
    for _ in children[1:]:
        opened_pane = plain(panes[-1])
        if opened_pane is None:
            break
        panes.append(opened_pane)
    if root:
        # Set once the root holds them all: on a lone pane a layout makes
        # a container in its place instead.
        call("pane.focus", {"pane": pane})
        call("command.run", {"line": f"layout {layout}"})
    built = [build(child, place) for child, place in zip(children, panes)]
    return built[0] if built else pane


def workspace_key(number):
    return "0" if number == 10 else str(number)


def top_level(layout_file):
    """Each workspace's count of top-level containers, and how many
    containers deep its deepest pane is (an exported layout's arena)."""
    with open(layout_file) as source:
        tree = json.load(source)["tree"]
    nodes = tree["nodes"]

    def kids(index):
        kind = (nodes[index].get("value") or {}).get("kind", {})
        return [child["idx"] for child in kind.get("container", {}).get("children", [])]

    def depth(index):
        below = kids(index)
        return 1 + max(map(depth, below)) if below else 0

    return {int(number): (len(kids(space["root"]["idx"])), depth(space["root"]["idx"]))
            for number, space in tree["workspaces"].items()}


# --------------------------------------------------------------- chapters

def tiling():
    c = "Tiling"
    step("COMMAND mode: i3's keys without $mod", c)
    shell("clear; echo 'imux: tiling like i3, sessions like tmux'", 1.5)
    step("Enter opens a terminal beside the focused one: six of them", c)
    keys("Enter", "Enter", "Enter", "Enter", "Enter", pause=0.7)
    step("h j k l move the focus", c)
    keys("h", "h", "h", "l", pause=0.6)
    step("s: the next opens below, in a container of its own", c)
    keys("s", "Enter", pause=1.0)
    step("b: the next beside, a level further down", c)
    keys("b", "Enter", pause=1.0)
    step("Shift+h/j/k/l moves a pane, out of its container too", c)
    keys("K", "J", pause=0.9)
    step("w: its container tabbed", c)
    keys("w", pause=1.8)
    step("Shift+s: stacked", c)
    keys("S", pause=1.8)
    step("e: back to a split", c)
    keys("e", pause=1.5)
    step("f: fullscreen, and back", c)
    keys("f", pause=1.5)
    keys("f", pause=1.0)
    step("a: the focus up to the parent container, Shift+a down again", c)
    keys("a", pause=1.0)
    keys("A", pause=1.0)
    step("u: undo the last change to the layout", c)
    keys("H", pause=0.8)
    keys("u", pause=1.2)


def many():
    c = "Ten workspaces"
    for number, (name, tree) in WORKSPACES.items():
        step(f"workspace {number}: {name}", c)
        keys(workspace_key(number), pause=0.6)
        first = focused()
        if first is None:
            continue
        call("pane.focus", {"pane": build(tree, first, root=True)})
        wait(2.0)
    start_market()
    step("1 to 9 and 0: every workspace, each one a key", c)
    for number in [1, *WORKSPACES]:
        keys(workspace_key(number), pause=1.0)
    keys("5", pause=0.6)
    step("five containers deep: v, then l goes down a level, h up", c)
    keys("v", pause=0.5)
    keys("G", "l", "j", "l", "j", "l", "j", "l", pause=0.6)
    keys("h", "h", "h", pause=0.5)
    keys("Escape", pause=0.6)
    step("$mod+g: the map, every pane at a glance", c)
    keys("M-g", pause=3.0)
    keys("Escape", pause=0.8)
    step(":explode spreads them out, :implode packs them back", c)
    command_line("explode", 3.0)
    command_line("implode", 1.5)
    keys("4", pause=0.6)
    step(":monitor: everything in progress, on every workspace", c)
    command_line("monitor", 3.5)
    command_line("monitor", 0.8)


def modes():
    c = "Modes"
    keys("1", pause=0.8)
    step("v: VISUAL, through the tree: j k siblings, h l up and down", c)
    keys("v", pause=0.8)
    keys("j", "j", "k", "h", "l", pause=0.7)
    keys("Escape", pause=0.8)
    step("r: RESIZE, h narrower l wider j taller k shorter", c)
    keys("r", pause=0.8)
    keys("l", "l", "l", "j", "j", "h", pause=0.5)
    keys("Escape", pause=0.8)
    step("i: INPUT, keys go to the program; $mod+i back to COMMAND", c)
    keys("i", pause=0.5)
    typed("echo typed in INPUT; uname -sr", 1.0)
    keys("M-i", pause=1.0)
    step("?: help, every key of the mode you are in", c)
    keys("?", pause=2.0)
    typed("split", 2.0, enter=False)
    keys("Escape", pause=0.8)
    step("Space: the leader, keys a step at a time", c)
    keys("Space", pause=2.5)
    keys("Escape", pause=0.8)
    step("d: the launcher", c)
    keys("d", pause=2.0)
    keys("Escape", pause=0.8)


def command_line_chapter():
    c = "Command line"
    step(": opens imux's command line, Tab completes", c)
    keys(":", pause=0.4)
    typed("lay", 0.4, enter=False)
    keys("Tab", pause=1.5)
    keys("Escape", "Escape", pause=0.6)
    step(":numbers on: line numbers in the pane", c)
    command_line("numbers on", 2.0)
    command_line("numbers off", 0.8)
    step(":timer +6s counts down in large digits", c)
    command_line("timer +6s", 0)
    # The timer holds the screen for six seconds, whatever the pace.
    if STOP.wait(7.0):
        raise Stopped


def kinds():
    c = "Pane kinds"
    keys("8", pause=0.8)
    step("an iterm: a box below, the output above", c)
    panes = call("pane.list") or []
    iterm = next((pane["pane"] for pane in panes if pane.get("status", {}).get("iterm")), None)
    if iterm:
        call("pane.focus", {"pane": iterm})
        wait(0.5)
        keys("i", pause=0.3)
        typed("ls --color=always /etc | head -20", 1.5)
        keys("M-i", pause=0.8)
    step("the chat pane: everyone in the session, and the mesh", c)
    chat = next((pane["pane"] for pane in panes if pane.get("kind") == "chat"), None)
    if chat:
        call("pane.focus", {"pane": chat})
        wait(0.5)
        keys("i", pause=0.3)
        typed("hello from the demo", 1.0)
        keys("M-i", pause=0.8)
    step(":stats: what you did, and what imux guessed you'd do next", c)
    run("stats", 2.5)
    keys("M-Q", pause=0.8)  # it floats, a pane: $mod+Shift+q closes it
    step("a terminal floating over the tiling", c)
    call("pane.popup", {"command": ["sh", "-c", "top -d 1"]})
    wait(2.5)
    keys("M-Q", pause=1.0)


def markets():
    c = "Markets"
    if not MARKET:
        # Run without the workspaces chapter: its own workspace built.
        name, tree = WORKSPACES[10]
        step(f"workspace 10: {name}", c)
        keys(workspace_key(10), pause=0.6)
        first = focused()
        if first is not None:
            call("pane.focus", {"pane": build(tree, first, root=True)})
            start_market()
            wait(2.5)
    keys("0", pause=0.8)
    quotes = MARKET.get("quotes")
    if not quotes:
        return
    step("a table pane: rows a program sends as JSON lines, live", c)
    call("pane.focus", {"pane": quotes})
    wait(2.5)
    step("f: fullscreen, then i to work the table", c)
    keys("f", pause=1.0)
    keys("i", pause=0.6)
    step("j k move on the rows; only they scroll, the headings stay", c)
    keys("j", "j", "j", "j", "j", "j", "j", "j", "j", "j", "j", pause=0.25)
    keys("g", pause=0.8)
    step("the colour code: a price that ticks shows ▲ green or ▼ red, and flashes", c)
    wait(4.0)
    step("Chg % by its sign; Bid in the buy tone, Ask in the sell tone", c)
    wait(3.0)
    step("a p: a price alert, above 99999: watched, its row turns blue", c)
    keys("j", pause=0.4)
    keys("a", pause=0.8)
    keys("p", pause=0.8)
    typed("99999", 0.6, enter=False)
    keys("C-s", pause=2.5)
    step("one below 99999 is hit at once: white on red, an alert to act on", c)
    keys("j", pause=0.4)
    keys("a", pause=0.6)
    keys("p", pause=0.6)
    keys("Tab", pause=0.3)
    typed("99999", 0.6, enter=False)
    keys("C-s", pause=3.5)
    step("amber: a move of 3% on the day (FX and crypto too, in their tabs)", c)
    wait(2.0)
    keys("g", pause=0.6)
    step("k from the first row goes up to the headings: l to Chg %, s sorts", c)
    keys("k", pause=0.6)
    keys("l", "l", "l", "l", "l", pause=0.35)
    keys("s", pause=1.2)
    keys("s", pause=1.5)
    step("a: a row's actions, as its source declared them", c)
    keys("j", pause=0.5)
    keys("a", pause=2.0)
    step("b: Buy, a form; Tab between fields, Ctrl+s sends it", c)
    keys("b", pause=1.5)
    keys("BSpace", "BSpace", "BSpace", pause=0.2)
    typed("250", 0.6, enter=False)
    keys("Tab", "Tab", "Tab", pause=0.4)
    typed("from the demo", 0.8, enter=False)
    keys("C-s", pause=2.0)
    step("filled: an alert here, a trade in the blotter, a position", c)
    keys("M-i", pause=0.5)
    keys("f", pause=1.5)
    trades = MARKET.get("trades")
    if trades:
        call("pane.focus", {"pane": trades})
        step("the blotter by side: buys green, sells red, your own fill blue", c)
        wait(3.0)
    book = MARKET.get("book")
    if book:
        call("pane.focus", {"pane": book})
        step("the order book: bids green, asks red, the inside market blue", c)
        wait(3.0)
    chart = MARKET.get("chart")
    if chart:
        call("pane.focus", {"pane": chart})
        step("candles for the book's instrument: up green, down red, the last price dashed", c)
        keys("f", pause=2.5)
        step("h l move the crosshair back and on: the top line reads its candle", c)
        keys("i", pause=0.4)
        keys("h", "h", "h", "h", "h", "h", "h", "h", pause=0.25)
        wait(1.5)
        step("- and + put the candles wider apart or closer; G follows the newest", c)
        keys("-", pause=1.2)
        keys("+", "G", pause=1.5)
        keys("M-i", pause=0.3)
        keys("f", pause=0.8)
    ladder = MARKET.get("ladder")
    if ladder:
        call("pane.focus", {"pane": ladder})
        step("the depth ladder: bid sizes left, asks right, on bars by size", c)
        keys("f", pause=2.5)
        step("j down to a price under the market, b: a buy order works there (blue)", c)
        keys("i", pause=0.4)
        keys("j", "j", pause=0.4)
        keys("b", pause=2.5)
        step("it fills when the price comes down to it: a trade, a position", c)
        wait(3.0)
        step("x cancels what still works at the cursor; c centres it again", c)
        keys("x", "c", pause=1.5)
        keys("M-i", pause=0.3)
        keys("f", pause=0.8)
    positions = MARKET.get("positions")
    if positions:
        # The new position: the last row (G), in sight.
        call("pane.focus", {"pane": positions})
        step("positions: quantity, P&L and P&L % by sign; one down 5% turns amber", c)
        keys("i", "G", pause=0.4)
        keys("M-i", pause=2.5)
    step("FDC3: the quotes and the order book share the red channel (their borders)", c)
    call("pane.focus", {"pane": quotes})
    wait(2.0)
    step("Enter on a quote: its context goes over the channel; the book follows", c)
    keys("i", pause=0.4)
    keys("j", "j", "Enter", pause=0.6)
    wait(2.0)
    step("a w: Chart raises fdc3.ViewChart; the order book handles that intent", c)
    keys("j", "j", pause=0.4)
    keys("a", pause=1.0)
    keys("w", pause=2.0)
    step("m: the menu; Columns: their numbers, l moves one, Enter hides it", c)
    keys("m", pause=2.0)
    keys("j", pause=0.6)
    keys("l", pause=1.0)
    keys("Enter", pause=1.2)
    keys("Enter", pause=0.8)
    step("Tab: the Alerts the source sent; Enter goes to the alert's row", c)
    keys("Tab", pause=2.5)
    keys("Escape", pause=0.6)
    keys("M-i", pause=0.8)


def nushell():
    c = "Nushell"
    if not shutil.which("nu"):
        step("nushell is not installed: its pane is left out", c)
        wait(1.5)
        return
    keys("0", pause=0.8)
    quotes = MARKET.get("quotes")
    step("a nushell pane: lines typed below, each one's value a block above", c)
    where = {"kind": "nu", "cwd": ROOT}
    if quotes:
        where["beside"] = quotes
    nu = (call("pane.open", where) or {}).get("pane")
    if not nu:
        return
    call("pane.focus", {"pane": nu})
    keys("f", pause=0.8)
    keys("i", pause=0.4)
    typed("ls crates | sort-by size --reverse | first 8", 2.0)
    step("a value that is a table is one: Ctrl+Up picks the block, j k s", c)
    keys("C-Up", pause=0.8)
    keys("j", "j", "j", pause=0.4)
    keys("s", pause=1.2)
    keys("Escape", pause=0.6)
    step("what a line does stays: a variable, the folder", c)
    typed("let n = (ls crates | length)", 0.6)
    typed("$'($n) crates in ($env.PWD | path basename)'", 1.8)
    step("on the red channel: $env.CONTEXT is what the channel said last", c)
    call("fdc3.join", {"pane": nu, "channel": "red"})
    typed("$env.CONTEXT", 2.0)
    step("follow: each quote picked runs the line again with its context", c)
    call("pane.run", {"pane": nu, "line": "follow on"})
    keys("M-i", pause=0.3)
    keys("f", pause=0.8)
    if quotes:
        call("pane.focus", {"pane": quotes})
        keys("i", pause=0.3)
        keys("j", "Enter", pause=1.5)
        keys("j", "Enter", pause=1.5)
        keys("M-i", pause=0.4)
    call("pane.run", {"pane": nu, "line": "follow off"})
    step("its rows: Enter broadcasts one, a w raises fdc3.ViewChart (the book takes it)", c)
    call("pane.focus", {"pane": nu})
    keys("i", pause=0.3)
    typed("[[ticker name]; [NVDA Nvidia] [AMZN Amazon]]", 1.2)
    keys("C-Up", pause=0.6)
    keys("j", "a", pause=1.0)
    keys("w", pause=2.0)
    keys("Escape", pause=0.4)
    keys("M-i", pause=0.8)


def signals():
    c = "Signals"
    keys("6", pause=0.6)
    step("failing commands, each pane weighed by its errors", c)
    wait(2.0)
    step("a notice: counted on the bar, said to the desktop when no one looks", c)
    call("notice.send", {"text": "disk almost full (not really)", "level": "warn", "pane": focused()})
    wait(1.5)
    step(":notices lists them", c)
    command_line("notices", 2.5)
    keys("Escape", pause=0.6)
    step("$mod+c: a pane's settings, its context channel among them", c)
    keys("M-c", pause=1.5)
    keys("j", pause=0.6)
    keys("Enter", pause=1.2)
    keys("j", "j", pause=0.6)
    keys("Enter", pause=1.2)
    keys("Escape", pause=0.8)


def streams():
    c = "Streams"
    keys("9", pause=0.8)
    source = focused()
    step("one pane reads another's output: imux stream -p N output", c)
    if source:
        reader = opened(f"imux stream -p {source} output | grep --line-buffered 7", "reader",
                        split="v")
        call("pane.focus", {"pane": source})
        wait(0.4)
        shell("clear; for i in $(seq 1 60); do echo line $i; sleep 0.08; done", 6.0)
        if reader:
            call("pane.close", {"pane": reader})
    step(":input finds what you typed; Enter pastes it back", c)
    command_line("input", 2.5)
    typed("seq", 1.5, enter=False)
    keys("Escape", pause=0.8)
    step("imux dag: a pipeline of tasks, each in a pane of its own", c)
    shell(f"clear; cd {ROOT} && imux dag examples/dag/demo.toml", 9.0)


def session():
    c = "Session"
    keys("1", pause=0.6)
    step("what the session costs, asked of it: frames, latency, memory", c)
    shell("clear; imux call session.metrics | head -c 700; echo", 3.0)
    step("the menu of everything; / searches it", c)
    command_line("menu", 2.5)
    keys("Escape", "Escape", "Escape", pause=0.4)
    exported = os.path.join(WORK, "layout.json")
    run(f"export-layout {exported}", 0.5)
    try:
        counts = top_level(exported)
    except (OSError, ValueError) as error:
        say_aside(f"layout: {error!r}")
        counts = {}
    for number, (count, depth) in sorted(counts.items()):
        say_aside(f"workspace {number}: {count} top-level containers, {depth} deep")


CHAPTERS = {"tiling": tiling, "many": many, "modes": modes, "cmdline": command_line_chapter,
            "kinds": kinds, "markets": markets, "nushell": nushell, "signals": signals, "streams": streams,
            "session": session}


def walk():
    try:
        wait(1.5)
        for name, chapter in CHAPTERS.items():
            if ONLY and name not in ONLY:
                continue
            try:
                chapter()
            except Stopped:
                raise
            except Exception as error:  # one chapter's trouble ends only it
                say_aside(f"{name}: {error!r}")
                keys("Escape", "Escape", pause=0.3)
        run("notices clear", 0.3)
        step("done: look around · Alt+Shift+e ends the demo")
    except Stopped:
        pass


# ------------------------------------------------------------------- main

def setup():
    os.makedirs(f"{WORK}/cfg/imux", exist_ok=True)
    os.makedirs(f"{WORK}/bin", exist_ok=True)
    # `imux` in the panes is this build, not whatever is installed.
    os.symlink(IMUX, f"{WORK}/bin/imux")
    ENV["PATH"] = f"{WORK}/bin:{ENV['PATH']}"
    # Every pane's shell: bash, no rc files, a short prompt.
    shell_path = f"{WORK}/shell"
    with open(shell_path, "w") as script:
        script.write("#!/bin/sh\nPS1='demo $ ' exec bash --norc --noprofile -i\n")
    os.chmod(shell_path, 0o755)
    ENV["SHELL"] = shell_path


def cleanup():
    STOP.set()
    for source in SOURCES:
        source.terminate()
    subprocess.run([IMUX, "kill", "-t", SESSION], env=ENV, capture_output=True)
    subprocess.run([*TMUX, "kill-server"], capture_output=True)
    if not os.environ.get("DEMO_KEEP"):
        shutil.rmtree(WORK, ignore_errors=True)
    else:
        print(f"demo: kept {WORK}")


def main():
    if not os.access(IMUX, os.X_OK):
        sys.exit(f"demo: no imux in {SOURCE}: make build first")
    if not shutil.which("tmux"):
        sys.exit("demo: needs tmux (it holds the client the demo presses keys in)")
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    setup()
    try:
        size = shutil.get_terminal_size((160, 45))
        cols, rows = (160, 45) if HEADLESS else (size.columns, size.lines)
        # Six containers side by side on every workspace: more than a
        # screen holds at imux's least width for a terminal or a table
        # (min_width 40), so the demo's own config lets them be narrower.
        os.makedirs(f"{WORK}/cfg/imux", exist_ok=True)
        with open(f"{WORK}/cfg/imux/config", "w") as config:
            config.write('pane "terminal" {\n    min_width 1\n}\npane "table" {\n    min_width 1\n}\n')
        subprocess.run([IMUX, "new", "-s", SESSION, "-d"], env=ENV, check=True, cwd=WORK)
        conf = f"{WORK}/tmux.conf"
        with open(conf, "w") as out:
            # Nothing of tmux's own: no prefix, no status line, keys straight through.
            out.write("set -g prefix None\nunbind-key -a\nset -g status off\n"
                      "set -sg escape-time 0\nset -g default-terminal tmux-256color\n"
                      "set -g mouse off\nset -g destroy-unattached off\n"
                      "set -g default-shell /bin/sh\n")
        subprocess.run([*TMUX, "-f", conf, "new-session", "-d", "-s", "demo",
                        "-x", str(cols), "-y", str(rows), f"exec {IMUX} attach -t {SESSION}"],
                       env=dict(ENV, SHELL="/bin/sh"), check=True, cwd=WORK)
        walker = threading.Thread(target=walk, daemon=True)
        walker.start()
        if HEADLESS:
            os.makedirs(HEADLESS, exist_ok=True)
            walker.join()
            snap("end")
            print(open(os.path.join(WORK, "demo.log")).read(), end="")
        else:
            # The person's terminal on the tmux session: when its client
            # detaches (Alt+Shift+e), the attach ends and so does the demo.
            subprocess.run([*TMUX, "attach", "-t", "demo"], env=dict(ENV, TERM=os.environ.get("TERM", "xterm-256color")))
    except KeyboardInterrupt:
        pass
    finally:
        cleanup()


if __name__ == "__main__":
    main()
