"""Recordings of imux, as asciicasts (asciinema's format), made by driving
a real client inside a detached tmux and reading its screen: scripted, so
they are made again whenever imux changes (`make casts`), never stale.

    python3 docs/casts/record.py BIN_DIR [NAME...]

BIN_DIR holds imux and imux-dag (target/debug). Each scenario writes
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

BIN = os.path.abspath(sys.argv[1])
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


def type_line(text, pause=1.0):
    """A line typed at a human pace, then Enter."""
    for char in text:
        # tmux reads a lone ; as its own separator.
        sent = r"\;" if char == ";" else char
        subprocess.run([*TMUX, "send-keys", "-t", "cast", "-l", sent], check=True)
        time.sleep(0.04)
    keys("Enter", pause=pause)


def tiling():
    keys("M-Enter", "M-Enter", pause=1.0)
    keys("M-h", "M-k", pause=0.8)
    type_line("echo three terminals, tiled as i3 tiles windows", 1.2)
    keys("M-w", pause=1.5)       # tabbed
    keys("M-e", pause=1.5)       # split again
    keys("M-2", pause=1.0)       # workspace 2
    keys("M-1", pause=1.5)


def dag():
    type_line("imux-dag examples/dag/demo.toml", 10.0)


def streams():
    keys("M-Enter", pause=1.0)
    keys("M-h", pause=0.6)
    # The reader first: pane 2's output, filtered.
    type_line("imux stream -p 2 output | grep --line-buffered 5", 1.0)
    keys("M-l", pause=0.6)
    type_line("for i in $(seq 1 40); do echo line $i; sleep 0.15; done", 7.5)
    keys("M-h", "C-c", pause=1.0)


def approve():
    type_line("imux-dag examples/dag/approve.toml", 3.0)
    keys("y", pause=4.0)       # in the pane that asks


SCENARIOS = {"tiling": tiling, "dag": dag, "streams": streams, "approve": approve}


def record(name):
    work = tempfile.mkdtemp(prefix="imux-cast-")
    # Every pane's shell: bash, no rc files, a bare prompt (no user or host).
    shell = os.path.join(work, "shell")
    with open(shell, "w") as script:
        script.write("#!/bin/sh\nPS1='$ ' exec bash --norc --noprofile -i\n")
    os.chmod(shell, 0o755)
    env = dict(os.environ, IMUX_DIR=f"{work}/run", XDG_STATE_HOME=f"{work}/state",
               XDG_CONFIG_HOME=f"{work}/cfg", PATH=f"{BIN}:{os.environ['PATH']}",
               PS1="$ ", HOME=work, TERM="xterm-256color",
               SHELL=shell)
    for var in ("IMUX", "IMUX_SESSION"):
        env.pop(var, None)
    subprocess.run([*TMUX, "kill-server"], stderr=subprocess.DEVNULL)
    try:
        subprocess.run([f"{BIN}/imux", "new", "-s", "demo", "-d"], env=env, check=True, cwd=ROOT)
        subprocess.run([*TMUX, "new-session", "-d", "-s", "cast", "-x", str(COLS), "-y", str(ROWS),
                        f"{BIN}/imux attach -t demo"], env=dict(env, SHELL="/bin/sh"), check=True)
        time.sleep(1.5)
        recorder = Recorder(name)
        recorder.thread.start()
        time.sleep(0.8)
        SCENARIOS[name]()
        recorder.save()
    finally:
        subprocess.run([f"{BIN}/imux", "kill", "-t", "demo"], env=env, capture_output=True)
        subprocess.run([*TMUX, "kill-server"], stderr=subprocess.DEVNULL)
        shutil.rmtree(work, ignore_errors=True)


for name in sys.argv[2:] or SCENARIOS:
    record(name)
