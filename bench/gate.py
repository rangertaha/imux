"""Performance gates: a session with a client attached (inside a detached
tmux, so drawing is measured), put under load, judged by the server's own
metrics (`session.metrics`). Exits 1 when a gate fails.

    python3 bench/gate.py IMUX

The limits are loose on purpose (CI machines are shared and noisy): they
catch a change that makes imux several times slower, not a few percent.
Each can be set by environment: GATE_IDLE_CPU (% of a core), GATE_FLOOD_S,
GATE_DRAW_P95_MS, GATE_INPUT_P95_MS, GATE_RSS_MB.
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time

IMUX = os.path.abspath(sys.argv[1])
DIR = os.environ.get("BENCH_DIR") or tempfile.mkdtemp(prefix="imux-gate-")
os.environ.update(
    IMUX_DIR=DIR + "/run", XDG_STATE_HOME=DIR + "/state", XDG_CONFIG_HOME=DIR + "/cfg"
)
for name in ("IMUX", "IMUX_SESSION"):
    os.environ.pop(name, None)
SESSION = "gate"
TMUX = ["tmux", "-L", "imux-gate"]
LIMITS = {
    "idle_cpu": float(os.environ.get("GATE_IDLE_CPU", 3)),
    "flood_s": float(os.environ.get("GATE_FLOOD_S", 20)),
    "draw_p95_ms": float(os.environ.get("GATE_DRAW_P95_MS", 25)),
    "input_p95_ms": float(os.environ.get("GATE_INPUT_P95_MS", 120)),
    "rss_mb": float(os.environ.get("GATE_RSS_MB", 200)),
}


def imux(*args):
    return subprocess.run([IMUX, *args], capture_output=True, text=True, check=True).stdout


def metrics():
    return json.loads(imux("call", "-t", SESSION, "session.metrics", "{}"))


def wait(what, done, secs=30):
    end = time.time() + secs
    while time.time() < end:
        if done():
            return
        time.sleep(0.1)
    sys.exit(f"gate: never {what}")


results = []


def gate(name, value, limit, unit):
    ok = value <= limit
    results.append(ok)
    print(f"{'ok  ' if ok else 'FAIL'} {name:34} {value:9.1f} {unit:3} (limit {limit:g})")


def main():
    subprocess.run([*TMUX, "kill-server"], stderr=subprocess.DEVNULL)
    imux("new", "-s", SESSION, "-d", "--", "sh")
    subprocess.run(
        [*TMUX, "new-session", "-d", "-x", "200", "-y", "50",
         f"env IMUX_DIR={DIR}/run {IMUX} attach -t {SESSION}"],
        check=True,
    )
    wait("attached", lambda: metrics()["clients"] == 1)
    # One pane shown at full size, the others in tabs: tabbed first, as
    # twelve side by side have no room (a terminal's least width).
    imux("run", "-t", SESSION, "layout tabbed")
    for _ in range(11):
        imux("open", "-t", SESSION, "--", "sh")
    time.sleep(2)

    # Idle: twelve shells, nothing happening.
    before = metrics()
    time.sleep(5)
    after = metrics()
    if after["cpu_ms"] is not None:
        gate("idle CPU, 12 panes", (after["cpu_ms"] - before["cpu_ms"]) / 50, LIMITS["idle_cpu"], "%")

    # A flood into the focused pane: a million lines.
    began = time.time()
    total = before["bytes_in"]
    imux("send", "-t", SESSION, "seq 1 1000000", "Enter")
    expected = total + 6_888_896  # seq's bytes; the terminal adds a CR a line
    wait("through the flood", lambda: metrics()["bytes_in"] >= expected, LIMITS["flood_s"] * 3)
    gate("1M lines through a pane", time.time() - began, LIMITS["flood_s"], "s")
    time.sleep(1)
    flooded = metrics()
    gate("draw p95", flooded["draw_us"].get("p95", 0) / 1000, LIMITS["draw_p95_ms"], "ms")
    if flooded["rss_kb"] is not None:
        gate("memory after the flood", flooded["rss_kb"] / 1024, LIMITS["rss_mb"], "MB")

    # Typing: keys through the client, each to the frame that shows it.
    for i in range(30):
        subprocess.run([*TMUX, "send-keys", "-t", "0", f"# {i}", "Enter"], check=True)
        time.sleep(0.05)
    time.sleep(0.5)
    typed = metrics()["input_to_frame_us"]
    gate("key to frame p95", typed.get("p95", 0) / 1000, LIMITS["input_p95_ms"], "ms")

    print(json.dumps(metrics(), indent=None)[:400])


try:
    main()
finally:
    subprocess.run([IMUX, "kill", "-t", SESSION], capture_output=True)
    subprocess.run([*TMUX, "kill-server"], stderr=subprocess.DEVNULL)
    if not os.environ.get("BENCH_DIR"):
        shutil.rmtree(DIR, ignore_errors=True)
sys.exit(0 if results and all(results) else 1)
