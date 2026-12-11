#!/usr/bin/env python3
"""Deploys, as deploy.rn asks: each `deploy` action comes on stdin as a
JSON line, {"action": "deploy", "params": {"env": ..., "force": ...}}.

What it writes on stdout, a JSON line each, imux does: {"progress": N,
"text": ...} shows its progress on the monitor ("done" ends it), and
{"trigger": NAME, "params": {...}} triggers an action. Any other line is
deploy.rn's on_line's; stderr is its on_error's.
"""

import json
import sys
import time


def say(**message):
    print(json.dumps(message), flush=True)


for line in sys.stdin:
    try:
        message = json.loads(line)
        params = message.get("params") or {}
        env = params["env"]
    except (ValueError, KeyError, AttributeError) as why:
        # A line it cannot read is said, once, on stderr; the next is read.
        print(f"not a deploy: {why}", file=sys.stderr, flush=True)
        continue
    if message.get("action") != "deploy":
        continue
    steps = ["building", "copying", "restarting"]
    if not params.get("force"):
        steps.insert(0, "checking")
    for done, step in enumerate(steps):
        say(progress=done * 100 // len(steps), text=f"{step} ({env})")
        time.sleep(1)
    say(progress="done")
    print(f"{env} is up", flush=True)
    say(trigger="deployed", params={"env": env, "ok": True})
