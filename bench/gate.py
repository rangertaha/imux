"""Performance gates: a session with a client attached (inside a detached
tmux, so drawing is measured), put under load, judged by the server's own
metrics (`session.metrics`). Exits 1 when a gate fails.

    python3 bench/gate.py IMUX

The limits are loose on purpose (CI machines are shared and noisy): they
catch a change that makes imux several times slower, not a few percent.
Each can be set by environment: GATE_IDLE_CPU (% of a core), GATE_FLOOD_S,
GATE_DRAW_P95_MS, GATE_INPUT_P95_MS, GATE_RSS_MB, GATE_FDC3_S (1000
broadcasts), GATE_FDC3_CPU_US (the server's CPU a broadcast) and
GATE_CHANNEL_DRAW (how many times a frame with channel colours may cost
one without).
"""

import json
import os
sys_path_bench = os.path.dirname(os.path.abspath(__file__))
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
    "fdc3_s": float(os.environ.get("GATE_FDC3_S", 6)),
    "fdc3_cpu_us": float(os.environ.get("GATE_FDC3_CPU_US", 2000)),
    "channel_draw": float(os.environ.get("GATE_CHANNEL_DRAW", 1.5)),
}


def imux(*args):
    done = subprocess.run([IMUX, *args], capture_output=True, text=True)
    if done.returncode != 0:
        sys.exit(f"gate: imux {' '.join(args)}: {done.stderr.strip()}")
    return done.stdout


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

    if os.environ.get("GATE_ONLY") == "fdc3":
        fdc3()
        return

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
    # INPUT first: in COMMAND, Return opens a pane and the rest are
    # commands, never typed.
    subprocess.run([*TMUX, "send-keys", "-t", "0", "i"], check=True)
    time.sleep(0.2)
    panes = len(call("pane.list", {}))
    for i in range(30):
        subprocess.run([*TMUX, "send-keys", "-t", "0", f"# {i}", "Enter"], check=True)
        time.sleep(0.05)
    time.sleep(0.5)
    typed = metrics()["input_to_frame_us"]
    if len(call("pane.list", {})) != panes:
        sys.exit("gate: the typing opened panes: the keys went to COMMAND, not the shell")
    if "# 29" not in imux("capture", "-t", SESSION):
        sys.exit("gate: the typing never reached the shell")
    gate("key to frame p95", typed.get("p95", 0) / 1000, LIMITS["input_p95_ms"], "ms")

    fdc3()
    print(json.dumps(metrics(), indent=None)[:400])


def call(method, params):
    return json.loads(imux("call", "-t", SESSION, method, json.dumps(params)))


def ticking():
    """The draw p95 of the frames a pane printing a line every 5 ms
    makes (600 of them, more than the 512 the metrics keep): those
    frames alone."""
    imux("send", "-t", SESSION, "for i in $(seq 600); do echo tick $i; sleep 0.005; done; echo TICK''ED", "Enter")
    wait("through the ticks", lambda: "TICKED\n" in imux("capture", "-t", SESSION), 60)
    return metrics()["draw_us"].get("p95", 0) / 1000


def fdc3():
    """FDC3 with 50 member panes on 10 channels: a frame with their
    colours drawn against one without, and 1000 broadcasts' time and
    the server's CPU for them."""
    # As tabs where there is no room: the panes before may fill it.
    for _ in range(50 - len(call("pane.list", {}))):
        call("pane.open", {"command": ["sleep", "600"], "room": "tabs"})
    call("pane.open", {"command": ["sh"], "room": "tabs"})  # shown, printing
    time.sleep(1)
    plain = ticking()
    for n in (9, 10):
        call("fdc3.channel.add", {"channel": f"gate.{n}"})
    channels = [c["id"] for c in call("fdc3.channels", {})["channels"]]
    panes = [p["pane"] for p in call("pane.list", {})]
    for i, pane in enumerate(panes):
        call("fdc3.join", {"pane": pane, "channel": channels[i % len(channels)]})
    coloured = ticking()
    print(f"     draw p95, no channels {plain:9.1f} ms")
    gate("draw p95, 50 panes on channels", coloured,
         max(plain * LIMITS["channel_draw"], plain + 2), "ms")

    sys.path.insert(0, sys_path_bench)
    from mcp import Mcp
    agent = Mcp(IMUX)
    before = metrics()
    began = time.time()
    for i in range(1000):
        text, failed = agent("broadcast_context", session=SESSION, channel=channels[i % len(channels)],
                             context={"type": "fdc3.instrument", "id": {"ticker": f"T{i}"}})
        if failed:
            sys.exit(f"gate: a broadcast failed: {text}")
    took = time.time() - began
    after = metrics()
    agent.p.stdin.close()
    agent.p.wait()
    gate("1000 FDC3 broadcasts, 50 panes", took, LIMITS["fdc3_s"], "s")
    if after["cpu_ms"] is not None:
        gate("server CPU a broadcast", (after["cpu_ms"] - before["cpu_ms"]), LIMITS["fdc3_cpu_us"], "us")


try:
    main()
finally:
    subprocess.run([IMUX, "kill", "-t", SESSION], capture_output=True)
    subprocess.run([*TMUX, "kill-server"], stderr=subprocess.DEVNULL)
    if not os.environ.get("BENCH_DIR"):
        shutil.rmtree(DIR, ignore_errors=True)
sys.exit(0 if results and all(results) else 1)
