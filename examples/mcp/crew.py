#!/usr/bin/env python3
"""A lead that runs a crew through imux's MCP server, as an AI agent would.

It speaks MCP (JSON-RPC over stdio) to `imux mcp`, so every step here is
a tool call Claude Code, or any MCP client, can make:

* start_session: a session named `crew`, its first pane a board that
  prints the crew's messages as they come (`imux sub 'crew.*'`);
* open_pane: a worker a pane, each running its task and, when done,
  publishing how it went (`imux pub crew.done ...`);
* wait_for and read_pane: the lead waits on the board, not on each pane,
  then reads the panes of those that failed;
* spawn_agent, read_agent, answer_agent, agent_result: an agent CLI in a
  pane (needs imux-agents in the session; --agent CLI to try it).

Watch it from another terminal: `imux attach -t crew -r`.

A task is NAME=COMMAND, run in the pane's shell; NAME@IMAGE=COMMAND runs
it in a container of that image (`docker run`, this folder at /work);
with --compose FILE, NAME@SERVICE=COMMAND runs it in that service of the
compose project (`docker compose exec`), each service its own image.

    examples/mcp/crew.py                       # three cargo test runs
    examples/mcp/crew.py 'lint=cargo clippy -q' 'docs=cargo doc -q'
    examples/mcp/crew.py 'py@python:3.13-slim=python -m compileall -q .' \
                         'docs@alpine:3=ls docs/*.md | wc -l'
    examples/mcp/crew.py --compose examples/mcp/compose.yaml \
                         'rust@rust=cargo test -q --locked -p imux-kernel' 'py@python=python -V'
    examples/mcp/crew.py --agent claude --prompt 'fix the failing test'
"""

import argparse
import json
import os
import re
import shlex
import subprocess
import sys

DEFAULT_TASKS = [
    "kernel=cargo test -q --offline -p imux-kernel",
    "core=cargo test -q --offline -p ctm-core",
    "store=cargo test -q --offline -p imux-store",
]


class Mcp:
    """An MCP client over a child's stdin and stdout."""

    def __init__(self, command):
        self.child = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.next_id = 0
        self.request("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                    "clientInfo": {"name": "crew", "version": "1"}})
        self.send({"jsonrpc": "2.0", "method": "notifications/initialized"})
        self.tools = {tool["name"] for tool in self.request("tools/list", {})["tools"]}

    def send(self, message):
        self.child.stdin.write(json.dumps(message) + "\n")
        self.child.stdin.flush()

    def request(self, method, params):
        self.next_id += 1
        self.send({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params})
        while True:
            line = self.child.stdout.readline()
            if not line:
                sys.exit("imux mcp ended")
            answer = json.loads(line)
            if answer.get("id") == self.next_id:
                if "error" in answer:
                    raise RuntimeError(answer["error"].get("message"))
                return answer["result"]

    def call(self, tool, **arguments):
        """A tool's text; an error's raised."""
        result = self.request("tools/call", {"name": tool, "arguments": arguments})
        text = "".join(part.get("text", "") for part in result.get("content", []))
        if result.get("isError"):
            raise RuntimeError(f"{tool}: {text}")
        return text

    def close(self):
        self.child.stdin.close()
        self.child.wait(timeout=10)


def say(text):
    print(f"lead: {text}", flush=True)


def in_container(where, command, cwd, compose, docker):
    """`command` as the pane runs it: in its shell, or in a container."""
    if not where:
        return command
    if compose:
        return (f"{docker} compose -f {shlex.quote(compose)} exec -T {shlex.quote(where)} "
                f"sh -c {shlex.quote(command)}")
    return (f"{docker} run --rm -v {shlex.quote(cwd)}:/work -w /work {shlex.quote(where)} "
            f"sh -c {shlex.quote(command)}")


def parse_task(text):
    """NAME[@WHERE]=COMMAND as (name, where, command)."""
    head, equals, command = text.partition("=")
    if not equals or not head or not command:
        sys.exit(f"a task is NAME=COMMAND or NAME@IMAGE=COMMAND: {text!r}")
    name, _, where = head.partition("@")
    return name, where or None, command


def run_crew(mcp, session, tasks, cwd, timeout):
    board = f"echo 'the board: the crew reports here'; imux sub -n {len(tasks)} 'crew.*'; exec sh"
    mcp.call("start_session", name=session, command=["sh", "-c", board], cwd=cwd)
    say(f"session {session} started; watch it: imux attach -t {session} -r")
    mcp.call("wait_for", session=session, text="the board", timeout_ms=10_000)
    panes = {}
    for name, command in tasks:
        # A worker's line: its task, then what it says on the crew's topic.
        line = (f"{command}; code=$?; imux pub crew.done \"{name} exit $code\"; "
                "echo; echo \"[$code] done\"; exec sh")
        opened = mcp.call("open_pane", session=session, command=["sh", "-c", line], cwd=cwd)
        panes[name] = int(re.search(r"\d+", opened).group())
        mcp.call("run_command", session=session, command=f"label {name}")
        say(f"{name}: pane {panes[name]}: {command}")
    # The board: one line a worker, as each ends.
    mcp.call("focus_pane", session=session, pane=1)
    reports = []
    for _ in range(timeout):
        # Each new line on the board wakes the lead; nothing is missed if
        # two land at once, as the board is read whole each time.
        text = mcp.call("read_pane", session=session, pane=1, scrollback=200)
        reports = [line for line in text.splitlines() if re.search(r" exit \d+\s*$", line)]
        if len(reports) >= len(tasks):
            break
        try:
            mcp.call("wait_for", session=session, pane=1, text=" exit ", fresh=True, timeout_ms=1000)
        except RuntimeError:
            pass  # a second went by with no news: read the board again
    else:
        say("timed out waiting for the crew")
    failed = []
    for line in reports:
        name, _, code = line.strip().rpartition(" exit ")
        say(f"{name} reported exit {code}")
        if code.strip() != "0" and name in panes:
            failed.append(name)
    for name in failed:
        tail = mcp.call("read_pane", session=session, pane=panes[name])
        say(f"{name} failed; its pane ends:\n" + "\n".join(tail.rstrip().splitlines()[-12:]))
    return failed


def run_agent(mcp, session, cli, prompt, cwd, timeout, command=None, waiting=()):
    if "spawn_agent" not in mcp.tools:
        say("no agent tools: this imux has no MCP agent tools")
        return
    try:
        how = {"command": command, "waiting": waiting} if command else {"cli": cli}
        spawned = mcp.call("spawn_agent", session=session, prompt=prompt, cwd=cwd, name="helper",
                           worktree=not command, **how)
    except RuntimeError as err:
        say(f"no agent: {err} (imux-agents in the session's extensions?)")
        return
    say(f"agent spawned: {spawned.strip()}")
    def state():
        agents = json.loads(mcp.call("list_agents", session=session))
        return next((a for a in agents if a.get("agent") == "helper"), {})

    def until(states):
        for _ in range(timeout):
            now = state()
            if now.get("state") in states:
                return now
            mcp.call("wait_for", session=session, pane=now.get("pane"), timeout_ms=1000)
        return state()

    now = until({"waiting", "done", "failed"})
    say(f"agent {now.get('state')}" + (f" on {now['because']!r}" if now.get("because") else ""))
    shown = json.loads(mcp.call("read_agent", session=session, agent="helper"))["text"]
    say("agent shows:\n" + shown.rstrip()[-600:])
    if now.get("state") == "waiting":
        # A real lead would decide from what it asks; this one says yes.
        mcp.call("answer_agent", session=session, agent="helper", text="1")
        say("answered it: 1")
        now = until({"done", "failed"})
        say(f"agent {now.get('state')}: {mcp.call('agent_result', session=session, agent='helper').strip()}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("tasks", nargs="*", help="NAME=COMMAND, a worker a task")
    parser.add_argument("--imux", default="imux", help="the imux program")
    parser.add_argument("--session", default="crew")
    parser.add_argument("--cwd", default=os.getcwd())
    parser.add_argument("--timeout", type=int, default=600, help="seconds to wait for a worker")
    parser.add_argument("--agent", help="an agent CLI to spawn too (claude, codex, aider, gemini, a profile)")
    parser.add_argument("--prompt", default="say what this repository is, in one line")
    parser.add_argument("--keep", action="store_true", help="leave the session running")
    parser.add_argument("--compose", help="a compose file: NAME@SERVICE runs in its service")
    parser.add_argument("--agent-in", metavar="SERVICE",
                        help="with --compose: run the --agent CLI in that service, as AGENT {prompt}")
    parser.add_argument("--waiting", action="append", default=[],
                        help="with --agent-in: text the agent shows when it waits for an answer")
    parser.add_argument("--docker", default="docker",
                        help="the docker program (default docker)")
    args = parser.parse_args()
    if args.compose:
        args.compose = os.path.abspath(args.compose)
    tasks = [
        (name, in_container(where, command, args.cwd, args.compose, args.docker))
        for name, where, command in map(parse_task, args.tasks or DEFAULT_TASKS)
    ]
    if args.compose:
        say(f"bringing up {args.compose}")
        subprocess.run(shlex.split(args.docker) + ["compose", "-f", args.compose, "up", "-d", "--wait"],
                       check=True)
    mcp = Mcp([args.imux, "mcp"])
    try:
        failed = run_crew(mcp, args.session, tasks, args.cwd, args.timeout)
        if args.agent:
            command = None
            if args.agent_in:
                if not args.compose:
                    sys.exit("--agent-in needs --compose")
                command = shlex.split(args.docker) + ["compose", "-f", args.compose, "exec", "-it",
                                                      args.agent_in, args.agent, "{prompt}"]
            run_agent(mcp, args.session, args.agent, args.prompt, args.cwd, 60, command, args.waiting)
        say("all passed" if not failed else f"failed: {', '.join(failed)}")
    finally:
        if not args.keep:
            try:
                mcp.call("kill_session", session=args.session)
            except RuntimeError:
                pass  # it never started
            if args.compose:
                subprocess.run(shlex.split(args.docker) + ["compose", "-f", args.compose, "down", "-t", "1"],
                               check=False)
        mcp.close()
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
