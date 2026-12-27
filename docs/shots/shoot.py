"""Screenshots of imux for the docs and the README, as SVG: a real client
driven inside a detached tmux, its screen read with its colours
(`tmux capture-pane -e`) and drawn in a terminal window's frame.
Scripted, so `make shots` makes them again whenever imux changes.

    python3 docs/shots/shoot.py BIN_DIR [NAME...]

BIN_DIR holds imux (target/debug). Each scene writes
docs/img/NAME.svg. The panes run in a throwaway home as user `demo`:
nothing of the machine they are made on shows.
"""

import html
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time

BIN = os.path.abspath(sys.argv[1])
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
OUT = os.path.join(ROOT, "docs", "img")
COLS, ROWS = 120, 34
TMUX = ["tmux", "-L", "imux-shot"]

# How a screen is drawn: draw.py, shared with the recordings.
sys.path.insert(0, HERE)
import draw  # noqa: E402


def screen_svg(name, title, screen):
    with open(os.path.join(OUT, f"{name}.svg"), "w") as file:
        file.write(draw.still(title, screen, COLS, ROWS))
    print(f"docs/img/{name}.svg")


def keys(*words, pause=0.5):
    """Keys to the client, as tmux names them (`M-Enter`, `C-c`)."""
    for word in words:
        subprocess.run([*TMUX, "send-keys", "-t", "shot", word], check=True)
        time.sleep(pause)


def type_line(text, pause=0.8):
    """A line typed into the focused terminal: INPUT (i), then back to
    COMMAND ($mod+i)."""
    keys("i", pause=0.1)
    for char in text:
        sent = r"\;" if char == ";" else char
        subprocess.run([*TMUX, "send-keys", "-t", "shot", "-l", sent], check=True)
    keys("Enter", pause=0.1)
    keys("M-i", pause=pause)      # at once: $mod+i toggles, and a pane
                                  # opened meanwhile would end INPUT itself


def screen():
    return subprocess.run([*TMUX, "capture-pane", "-p", "-e", "-t", "shot"],
                          capture_output=True, text=True).stdout


def workspace():
    """Three terminals tiled: an editor, the session's panes, a history."""
    type_line("nvim -u NONE -n -c 'syntax on' -c 'set number' examples/dag/demo.toml", 1.2)
    keys("M-Enter", pause=1.0)
    type_line("clear; imux panes", 0.6)
    type_line("ls --color=always examples examples/extensions", 0.8)
    keys("M-v", pause=0.3)        # the next pane below
    keys("M-Enter", pause=1.0)    # a new terminal there
    type_line("clear; git log --graph --color=always "
              "--format='%C(yellow)%h%Creset %<(44,trunc)%s' | head -12", 1.0)


def dashboard():
    """Four terminals, each named: Rust in an editor, the history as a
    graph, the files as a tree, the session's panes."""
    type_line("git show HEAD:crates/imux/src/server.rs | nvim -R -u NONE -n "
              "-c 'syntax on' -c 'set ft=rust number' -c 'normal 40G' -", 1.2)
    command_line("label editor", 0.3)
    keys("M-Enter", pause=1.0)
    type_line("clear; git log --graph --color=always --decorate "
              "--format='%C(yellow)%h%Creset %<(36,trunc)%s' | head -15", 0.8)
    command_line("label history", 0.3)
    command_line("split v", 0.3)
    keys("M-Enter", pause=1.0)
    type_line("clear; tree -C -L 2 --noreport examples | head -16", 0.8)
    command_line("label files", 0.3)
    command_line("split h", 0.3)
    keys("M-Enter", pause=1.0)
    type_line("clear; imux panes", 0.8)
    command_line("label panes", 0.3)


def hero():
    dashboard()
    keys("M-h", "M-h", pause=0.8)  # the editor focused
    return "imux · four terminals tiled, each named"


def tabbed():
    dashboard()
    keys("M-k", pause=0.4)        # the history
    command_line("layout tabbed", 1.0)
    return "imux · the right column tabbed: a tab each, the history in front"


def stacked():
    dashboard()
    keys("M-k", pause=0.4)
    command_line("layout stacking", 1.0)
    return "imux · the right column stacked: a title row each"


def floating():
    dashboard()
    keys("M-Enter", pause=1.5)
    command_line("floating toggle", 1.5)
    type_line("clear; git show --stat=64 --color=always --format='%C(yellow)%h%Creset %<(50,trunc)%s%n' "
              "HEAD | head -16", 0.8)
    command_line("label popup", 1.0)
    return "imux · a floating pane over the tiling"


def explode():
    dashboard()
    command_line("explode", 1.2)
    return "imux · explode: the tree drawn apart, each container boxed"


def menu():
    workspace()
    keys("Space", "s", pause=0.3)  # the leader's session layer
    keys("m", pause=1.0)          # the menu, on the active pane's items
    keys("Down", "Down", "Down", "Down", "Down", pause=0.3)
    return "imux · one menu: each item's command and key"


def carousel():
    """Four terminals in one row, turned into a carousel."""
    type_line("nvim -u NONE -n -c 'syntax on' -c 'set number' examples/dag/demo.toml", 1.0)
    keys("M-Enter", pause=0.8)
    type_line("clear; imux panes", 0.6)
    keys("M-Enter", pause=0.8)
    type_line("clear; git log --color=always --format='%C(yellow)%h%Creset %<(40,trunc)%s' | head -20", 0.6)
    keys("M-Enter", pause=0.8)
    type_line("clear; ls --color=always -R examples | head -24", 0.6)
    keys("M-j", pause=0.4)
    command_line("layout carousel", 1.2)
    # Printed again at the open card's width: a terminal keeps lines
    # wrapped at the width they were printed at.
    type_line("clear; git log --color=always --format='%C(yellow)%h%Creset %<(58,trunc)%s' | head -30", 1.0)

    return "imux · the carousel layout: the pane in front, its neighbours behind"


def command():
    workspace()
    keys(":", pause=0.4)          # COMMAND's command line
    for char in "layout ":
        subprocess.run([*TMUX, "send-keys", "-t", "shot", "-l", char], check=True)
    time.sleep(1.0)
    return "imux · COMMAND and the command line"


def dag():
    type_line("imux dag examples/dag/demo.toml", 7.0)
    return "imux dag · a pipeline, a pane a task"


def command_line(text, pause=0.6):
    """A command on COMMAND's command line (`:`)."""
    keys(":", pause=0.3)
    subprocess.run([*TMUX, "send-keys", "-t", "shot", "-l", text], check=True)
    keys("Enter", pause=pause)


def places():
    """The editor yanked in the map and put again on the right: one
    terminal in two places, the smaller showing it cropped."""
    workspace()
    keys("M-h", pause=0.4)        # the editor
    keys("M-g", "y", "Escape", pause=0.5)
    keys("M-l", "M-j", pause=0.4)  # the history, bottom right
    keys("M-g", "p", "Enter", pause=1.0)
    keys("M-h", pause=1.0)        # the editor's own place focused
    return "imux · one terminal in two places: the map's y, then p"


JOBS = ["fetch", "unpack", "lint", "test", "build", "docs", "bench", "pack", "sign", "upload"]


def jobs(split):
    """A pane a job, each named, described and in progress (its command
    runs on: progress goes as it ends); `split`: the next one below (else
    beside)."""
    for n, job in enumerate(JOBS):
        if n:
            keys("M-Enter", pause=0.6)
        done = (n * 37 + 20) % 100
        type_line(f"clear; printf '\\e]9;4;1;{done}\\a'; echo {job}: {done}% of {job} done; sleep 600", 0.4)
        command_line(f"label {job}", 0.3)
        command_line(f"describe {job} step, {done}% done", 0.3)
        if split and not n:
            command_line("split vertical", 0.3)


def compact():
    """Ten jobs one above the other, too short to use: drawn compact,
    each its name, its description filled as its progress bar."""
    jobs(split=True)
    keys("M-k", "M-k", "M-k", "M-k", pause=0.8)
    return "imux · compact panes: a row each, its description its progress bar"


def monitor():
    """Ten jobs side by side, too narrow for more than a tile; :monitor
    lists every pane in progress."""
    jobs(split=False)
    for _ in range(9):
        keys("M-h", pause=0.2)
    command_line("monitor", 1.2)
    return "imux · :monitor, every pane in progress in a list"


def scrollback():
    """A terminal's scrollback in VISUAL: a search's matches marked, a
    selection made across the log."""
    type_line("clear; git log --color=always --format='%C(yellow)%h%Creset %<(80,trunc)%s' | head -60", 1.0)
    keys("v", pause=0.4)          # VISUAL
    keys("Enter", pause=0.6)      # into the scrollback
    keys("/", pause=0.3)
    for char in "fix":
        subprocess.run([*TMUX, "send-keys", "-t", "shot", "-l", char], check=True)
    keys("Enter", pause=0.6)
    keys("n", pause=0.3)
    keys("V", pause=0.3)          # a selection of whole lines
    keys("j", "j", "j", pause=0.3)
    return "imux · the scrollback: a search's matches marked, three lines selected"


def typed(text, pause=0.3):
    """Characters, nothing after (a finder's query, a prompt)."""
    subprocess.run([*TMUX, "send-keys", "-t", "shot", "-l", text], check=True)
    time.sleep(pause)


def errors():
    """Three panes, one whose last command failed: its edge and the
    bar weighed by the error."""
    type_line("clear; cargo --version >/dev/null 2>&1; echo build: ok", 0.6)
    command_line("label build", 0.3)
    keys("M-Enter", pause=0.8)
    type_line("clear; echo 'running 12 tests'; echo 'test parse ... FAILED'; false", 0.8)
    command_line("label test", 0.3)
    keys("s", "Enter", pause=0.8)
    type_line("clear; echo deploy waits for test", 0.6)
    command_line("label deploy", 0.3)
    keys("M-h", pause=1.0)
    return "imux · a failed command weighs on its pane and the tree"


def iterm():
    """An iterm: commands typed in the box at its foot, each one's
    output a block above, its folder, status and time on the line."""
    command_line("open iterm", 1.2)
    for line in ("ls examples", "git log --oneline -5", "grep -c run examples/dag/demo.toml"):
        keys("i", pause=0.1)
        typed(line, 0.2)
        keys("Enter", pause=1.0)
        keys("M-i", pause=0.4)
    return "imux · the iterm: a box below, each command's output a block above"


def sessions():
    """The session chooser over three running sessions."""
    type_line("clear; imux new -s web -d; imux new -s db -d; imux ls", 1.2)
    command_line("host sessions", 1.2)
    return "imux · the session chooser: every running session, one key away"


def history():
    """The input-history finder: lines typed earlier, found again by a
    few letters, the one picked previewed."""
    for line in ("git status --short", "cargo test -p imux-mesh", "git log --oneline -3",
                 "cargo build --release", "grep -rn todo examples | head"):
        type_line(line, 0.4)
    type_line("clear", 0.4)
    command_line("input", 1.0)
    typed("cargo", 1.2)
    return "imux · the input-history finder: what you typed, found again"


def chat():
    """The chat's pane, a few messages said in it."""
    command_line("uname demo", 0.3)
    command_line("status busy", 0.3)
    for line in ("build is green on develop", "taking the mesh tests next",
                 "ping me if the cluster run fails"):
        command_line(f"chat {line}", 0.3)
    command_line("chat", 1.2)
    return "imux · the chat: people on the session, their messages and status"


def notes():
    """Notes: a few written, the finder over their titles."""
    for title, line in (("release checklist", "tag, then watch the release run"),
                        ("mesh: key rotation", "peers follow a handover by themselves"),
                        ("ideas for the bar", "a chip for transfers")):
        command_line(f"note {title}", 1.0)
        typed(f"Go{line}", 0.2)       # the note opens in an editor: a line, saved
        keys("Escape", pause=0.2)
        typed(":wq", 0.1)
        keys("Enter", pause=1.0)
    command_line("notes", 1.2)
    return "imux · notes: kept with the session, found by their titles"


def market(what, layout):
    """The made-up market's `what` filling panes that open below its
    shell, the shell then sent to another workspace (the script runs on
    there) and the panes left laid out `layout`."""
    command_line("split v", 0.3)
    type_line(f"clear; examples/market/market.py {what} >/dev/null &", 4.0)
    for _ in what.split():
        keys("M-k", pause=0.2)        # up to the shell
    command_line("move container to workspace 9", 1.0)
    command_line(f"layout {layout}", 1.5)


def tables():
    """Quotes, the order book and positions: a table pane each."""
    market("quotes book positions", "splitv")
    keys("M-k", "M-k", pause=0.3)     # the quotes
    keys("j", "j", pause=1.5)
    return "imux · table panes: quotes, an order book and positions, filled by a script"


def charts():
    """The order book's instrument as candles and a depth ladder."""
    market("chart ladder", "splith")
    time.sleep(3.0)
    return "imux · a candlestick chart and a depth ladder, filled by a script"


def channels():
    """Two tables joined on an FDC3 channel, the channels pane open."""
    market("quotes book", "splitv")
    command_line("open channels", 1.5)
    return "imux · FDC3: the channels pane, and the panes joined to each"


def stats():
    """:stats: how the session is used, as charts."""
    for line in ("ls examples", "git log --oneline -3", "echo build ok",
                 "ls examples/market", "clear"):
        type_line(line, 0.3)
    for line in ("panes", "layout tabbed", "layout default"):
        command_line(line, 0.3)
    command_line("stats", 2.5)
    return "imux · :stats: panes, keys and commands as you use them"


def settings():
    """:set alone: every setting, its value and where it comes from."""
    workspace()
    command_line("set", 1.2)
    return "imux · :set: every setting, its value now, kept in the config"


def tasks():
    """A Rune plugin's pane drawn from widgets: examples/rune's tasks,
    two of them run first."""
    type_line("mkdir -p $XDG_CONFIG_HOME/imux/plugins && "
              "cp examples/rune/plugins/tasks.rn $XDG_CONFIG_HOME/imux/plugins/ && clear", 0.6)
    command_line("reload", 1.5)
    command_line("task build", 0.3)
    command_line("task test", 3.0)
    command_line("open tasks", 1.5)
    return "imux · a Rune script's pane, drawn from widgets: a list, a table, a gauge, buttons"


def nushell():
    """The nushell pane: lines typed in its box, tables above."""
    command_line("open nu", 2.0)
    for line in ("ls examples | where type == dir | select name modified",
                 "open examples/dag/demo.toml | get task | columns",
                 "sys host | select name kernel_version"):
        keys("i", pause=0.1)
        typed(line, 0.2)
        keys("Enter", pause=2.5)
        keys("M-i", pause=0.4)
    return "imux · the nushell pane: a box below, each line's result above, tables as tables"


def find():
    """/: a pane found by a few letters of its name or output."""
    dashboard()
    keys("/", pause=0.5)
    typed("hist", 1.5)
    return "imux · / finds a pane by its name, program or output, the most used first"


def help_keys():
    """`?`: every key of the mode, one row for each thing it does."""
    workspace()
    keys("?", pause=1.5)
    return "imux · ? shows every key as bound, a row for each thing it does"


def config():
    """The config open in an editor, a theme included on its last line,
    the session drawn in it."""
    dashboard()
    keys("M-h", "M-h", pause=0.5)
    type_line(":q!", 0.8)
    type_line("printf '%s\\n' '# ~/.config/imux/config' '' 'keys i3' 'set $mod Alt' 'hints on' "
              "'set $scrollback 5000' 'workspace 1 code' 'bindsym $mod+t open' '' "
              "'include themes/ocean' > $XDG_CONFIG_HOME/imux/config; imux reload; "
              "nvim -u NONE -n -c 'syntax on' -c 'set number ft=conf' $XDG_CONFIG_HOME/imux/config", 2.5)
    return "imux · a theme included in the config, the session drawn in it as it is saved"


def free_port(wanted):
    """`wanted` when nothing here listens on it, else any that is free."""
    for port in (wanted, 0):
        with socket.socket() as probe:
            # As a server does: one just closed is free.
            probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            try:
                probe.bind(("127.0.0.1", port))
                return probe.getsockname()[1]
            except OSError:
                pass
    raise SystemExit("no port is free")


def imux(env, *words):
    return subprocess.run([f"{BIN}/imux", *words], env=env, check=True,
                          capture_output=True, text=True).stdout.strip()


def web1(more=""):
    """A mesh of two: this session's node, `laptop`, and `web1`, a second
    session with folders of its own; `more` goes in web1's mesh.toml."""
    here, work = ENV, ENV["HOME"]
    there = dict(here, **{name: f"{work}/web1/{folder}" for name, folder in
                          (("IMUX_DIR", "run"), ("XDG_STATE_HOME", "state"),
                           ("XDG_CONFIG_HOME", "cfg"), ("IMUX_KEYCHAIN_DIR", "keychain"))})
    os.makedirs(f"{there['XDG_CONFIG_HOME']}/imux")
    ours, theirs = free_port(0), free_port(0)
    ids = [imux(env, "mesh", "id") for env in (here, there)]
    at = "/ip4/127.0.0.1/udp/{}/quic-v1"
    for env, port, peer, peer_id, peer_port, own in ((here, ours, "web1", ids[1], theirs, ""),
                                                     (there, theirs, "laptop", ids[0], ours, more)):
        with open(f"{env['XDG_CONFIG_HOME']}/imux/mesh.toml", "w") as file:
            file.write(f'listen = ["{at.format(port)}"]\n{own}[peer.{peer}]\nid = "{peer_id}"\n'
                       f'role = "operator"\naddr = ["{at.format(peer_port)}"]\n')
    AFTER.append(lambda: imux(there, "kill", "-t", "web1"))
    imux(there, "new", "-s", "web1", "-d")
    imux(there, "mesh", "start")
    imux(here, "mesh", "start")
    time.sleep(2.0)


def proxy():
    """The mesh's proxy in a pane, and curl reaching a node by its name."""
    site, port = f"{ENV['HOME']}/site", free_port(8080)
    os.makedirs(site)
    with open(f"{site}/index.html", "w") as page:
        page.write("hello from web1\n")
    server = subprocess.Popen([sys.executable, "-m", "http.server", str(port), "-b", "127.0.0.1",
                               "-d", site], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    AFTER.append(lambda: (server.kill(), server.wait()))
    web1(f'[forward]\nallow = ["localhost:{port}"]\nrole = "operator"\n')
    local = free_port(1080)
    command_line(f"proxy {local}", 2.5)
    command_line("label proxy", 0.3)
    keys("M-h", pause=0.5)
    command_line("label laptop", 0.3)
    type_line("clear", 0.5)
    type_line(f"curl -x socks5h://127.0.0.1:{local} http://web1.mesh:{port}", 3.0)
    type_line(f"curl -sS -x socks5h://127.0.0.1:{local} http://example.com", 1.5)
    return "imux · the mesh's proxy in a pane: web1's port by its name, and nothing else"


def rotate():
    """The node's key rotated, and the peer that has taken the new one."""
    web1()
    type_line("clear", 0.5)
    type_line("imux mesh key rotate | jq '{was, new, took}'", 3.0)
    type_line("imux mesh key rotate --status | jq -c '{took, waiting, refused}'", 1.5)
    return "imux · a node's key rotated: web1 has taken the new one"


def backup():
    """A backup made, its passphrase asked for twice, and what is in it."""
    imux(ENV, "mesh", "id")       # a key of the node's to back up
    type_line("clear", 0.5)
    type_line("imux backup ~/imux.age", 1.5)
    type_line("correct horse battery staple", 0.8)
    type_line("correct horse battery staple", 3.0)
    type_line("imux restore ~/imux.age --list", 1.5)
    type_line("correct horse battery staple", 3.0)
    return "imux · a backup sealed with a passphrase, and what is in it"


def ascii_only():
    """The dashboard on a client that has ASCII alone (CLIENT)."""
    dashboard()
    keys("M-h", "M-h", pause=0.8)
    return "imux · IMUX_GLYPHS=ascii: the same session on a console with no line drawing"


# What a scene that starts more than a client needs: the session's
# environment, and what to stop after it.
ENV = {}
AFTER = []
# A scene's own settings for its client.
CLIENT = {"ascii": {"IMUX_GLYPHS": "ascii"}}

SCENES = {"hero": hero, "scrollback": scrollback, "tabbed": tabbed, "stacked": stacked, "floating": floating,
          "explode": explode, "menu": menu, "carousel": carousel, "command": command, "dag": dag,
          "places": places, "compact": compact,
          "monitor": monitor, "errors": errors, "iterm": iterm, "sessions": sessions,
          "history": history, "chat": chat, "notes": notes, "tables": tables,
          "charts": charts, "channels": channels, "stats": stats, "settings": settings,
          "help": help_keys, "tasks": tasks, "nushell": nushell, "find": find,
          "config": config, "proxy": proxy, "rotate": rotate, "backup": backup,
          "ascii": ascii_only}


def shoot(name):
    work = tempfile.mkdtemp(prefix="imux-shot-")
    # Named bash: imux hooks a shell by its name (errors, the iterm's blocks).
    os.makedirs(os.path.join(work, "sh"))
    shell = os.path.join(work, "sh", "bash")
    with open(shell, "w") as script:
        script.write("#!/bin/bash\nPS1='\\[\\033[1;36m\\]~/imux\\[\\033[0m\\] $ ' exec bash --norc --noprofile -i\n")
    os.chmod(shell, 0o755)
    env = dict(os.environ, IMUX_DIR=f"{work}/run", XDG_STATE_HOME=f"{work}/state",
               XDG_CONFIG_HOME=f"{work}/cfg", IMUX_KEYCHAIN_DIR=f"{work}/keychain", PATH=f"{BIN}:{os.environ['PATH']}",
               HOME=work, TERM="xterm-256color", COLORTERM="truecolor",
               SHELL=shell, USER="demo", LOGNAME="demo", GIT_PAGER="cat")
    for var in ("IMUX", "IMUX_SESSION"):
        env.pop(var, None)
    # The scenes press i3's keys (COMMAND first, not imux's simple ones),
    # tile four and more terminals on a small screen, and run a dag.
    os.makedirs(f"{work}/cfg/imux")
    with open(f"{work}/cfg/imux/config", "w") as settings:
        settings.write('keys i3\nservice dag on\npane "terminal" {\n    min_width 5\n}\n')
    ENV.clear()
    ENV.update(env)
    project = os.path.join(work, "imux")
    shutil.copytree(os.path.join(ROOT, "examples"), os.path.join(project, "examples"),
                    ignore=shutil.ignore_patterns("__pycache__"))
    # A history to show: the repository's own, its subjects alone.
    subprocess.run(["git", "clone", "-q", "--depth", "40", f"file://{ROOT}", os.path.join(work, "git")],
                   check=True, capture_output=True)
    shutil.move(os.path.join(work, "git", ".git"), os.path.join(project, ".git"))
    subprocess.run([*TMUX, "kill-server"], stderr=subprocess.DEVNULL)
    try:
        subprocess.run([f"{BIN}/imux", "new", "-s", "demo", "-d"], env=env, check=True, cwd=project)
        subprocess.run([*TMUX, "new-session", "-d", "-s", "shot", "-x", str(COLS), "-y", str(ROWS),
                        f"{BIN}/imux attach -t demo"], env=dict(env, SHELL="/bin/sh", **CLIENT.get(name, {})), check=True,
                       cwd=project)
        subprocess.run([*TMUX, "set", "-g", "default-terminal", "tmux-256color"], check=False)
        time.sleep(1.5)
        title = SCENES[name]()
        time.sleep(0.5)
        screen_svg(name, title, screen())
    finally:
        while AFTER:
            try:
                AFTER.pop()()
            except (OSError, subprocess.SubprocessError) as why:
                print(f"{name}: {why}", file=sys.stderr)
        subprocess.run([f"{BIN}/imux", "kill", "-t", "demo"], env=env, capture_output=True)
        subprocess.run([*TMUX, "kill-server"], stderr=subprocess.DEVNULL)
        shutil.rmtree(work, ignore_errors=True)


for name in sys.argv[2:] or SCENES:
    shoot(name)
