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
    examples/mcp/crew.py --cluster target/cluster 'a@node1=uname -a' 'b@node2=nproc'

With --cluster (a cluster from `make cluster`), the crew runs in its host
session, `cluster`, and NAME@NODE=COMMAND runs COMMAND in that container
over the mesh (`imux-mesh run`). Each such worker says it is done from
inside its container (`imux pub crew.done` there): the board here hears
it only through the node's crew.* channel, a QUIC stream of its own.
"""

import argparse
import json
import os
import re
import shlex
import shutil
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


def mesh_program(imux):
    """imux-mesh: beside the imux program in use, else on PATH."""
    found = shutil.which(imux) or imux
    beside = os.path.join(os.path.dirname(found), "imux-mesh")
    return beside if os.path.exists(beside) else "imux-mesh"


def on_node(name, node, command, cluster, mesh):
    """`command` run on cluster node `node` over the mesh, saying it is done
    from there (crew.done, published in the node's session, comes back
    over its channel)."""
    there = (f"{command}; code=$?; imux pub crew.done {shlex.quote(name + ' exit ')}\"$code\"; "
             "exit $code")
    return (f"{shlex.quote(mesh)} --config {shlex.quote(os.path.join(cluster, 'host/mesh.toml'))} "
            f"--key {shlex.quote(os.path.join(cluster, 'host/key'))} run {shlex.quote(node)} -- "
            f"sh -c {shlex.quote(there)}")


def agent_on_node(name, node, cli, args, cluster, mesh):
    """Agent CLI `cli` run on cluster node `node` over the mesh, in the
    repository there (/work), saying it is done from there as a worker
    does (crew.done, back over the node's channel)."""
    there = 'name=$1; shift; "$@"; code=$?; imux pub crew.agent "$name exit $code"; exit $code'
    return [mesh, "--config", os.path.join(cluster, "host/mesh.toml"),
            "--key", os.path.join(cluster, "host/key"), "run", node, "--cwd", "/work", "--",
            "sh", "-c", there, "sh", name, cli, "{prompt}", *args]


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


def run_crew(mcp, session, tasks, cwd, timeout, joined=False, imux="imux"):
    """Runs `tasks` (NAME, COMMAND, SAYS: whether it says it is done itself,
    from a node), a pane each, and waits on the board. In a session of its
    own, or, `joined`, in one running already (a cluster's). The panes it
    opened, and its failed workers' names."""
    imux = shlex.quote(imux)
    board = f"echo 'the board: the crew reports here'; {imux} sub -n {len(tasks)} crew.done; exec sh"
    if joined:
        opened = mcp.call("open_pane", session=session, command=["sh", "-c", board], cwd=cwd)
        board_pane = int(re.search(r"\d+", opened).group())
        say(f"crew in session {session}; watch it: imux attach -t {session} -r")
    else:
        mcp.call("start_session", name=session, command=["sh", "-c", board], cwd=cwd)
        board_pane = 1
        say(f"session {session} started; watch it: imux attach -t {session} -r")
    mcp.call("wait_for", session=session, pane=board_pane, text="the board", timeout_ms=10_000)
    panes = {}
    for name, command, says in tasks:
        # A worker's line: its task, then what it says on the crew's topic
        # (a node's says it there, its channel bringing it here).
        tell = "" if says else f"{imux} pub crew.done {shlex.quote(name + ' exit ')}\"$code\"; "
        line = f"{command}; code=$?; {tell}echo; echo \"[$code] done\"; exec sh"
        opened = mcp.call("open_pane", session=session, command=["sh", "-c", line], cwd=cwd)
        panes[name] = int(re.search(r"\d+", opened).group())
        mcp.call("run_command", session=session, command=f"label {name}")
        say(f"{name}: pane {panes[name]}: {command}")
    # The board: one line a worker, as each ends.
    mcp.call("focus_pane", session=session, pane=board_pane)
    reports = []
    for _ in range(timeout):
        # Each new line on the board wakes the lead; nothing is missed if
        # two land at once, as the board is read whole each time.
        text = mcp.call("read_pane", session=session, pane=board_pane, scrollback=200)
        reports = [line for line in text.splitlines() if re.search(r" exit \d+\s*$", line)]
        if len(reports) >= len(tasks):
            break
        try:
            mcp.call("wait_for", session=session, pane=board_pane, text=" exit ", fresh=True,
                     timeout_ms=1000)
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
    missing = [name for name in panes if not any(line.strip().startswith(f"{name} exit ")
                                                 for line in reports)]
    for name in missing:
        say(f"{name} never reported")
    return [board_pane, *panes.values()], failed + missing


def run_agents(mcp, session, agents, cwd, timeout, cli=None, command=None, waiting=(),
               commands=None):
    """Spawns each of `agents` (NAME, PROMPT) at once, waits for them all
    to finish, answering any that asks with 1, and says what each found.
    `commands` gives an agent a command of its own (one on a cluster's
    node), else `command`, else `cli`. Its failed agents' names."""
    if "spawn_agent" not in mcp.tools:
        say("no agent tools: this imux has no MCP agent tools")
        return [name for name, _ in agents]
    commands = commands or {}
    heard = None
    if commands:
        # What the agents on nodes say as they end, over their channels.
        line = f"echo 'the agents report here'; imux sub crew.agent; exec sh"
        opened = mcp.call("open_pane", session=session, command=["sh", "-c", line], cwd=cwd)
        heard = int(re.search(r"\d+", opened).group())
        mcp.call("wait_for", session=session, pane=heard, text="report here", timeout_ms=10_000)
    for name, prompt in agents:
        own = commands.get(name, command)
        how = {"command": own, "waiting": list(waiting)} if own else {"cli": cli}
        try:
            spawned = json.loads(mcp.call("spawn_agent", session=session, prompt=prompt, cwd=cwd,
                                          name=name, worktree=not own, **how))
        except RuntimeError as err:
            say(f"no agent {name}: {err} (imux-agents in the session's extensions?)")
            return [name for name, _ in agents]
        say(f"agent {name}: pane {spawned.get('pane')}: {prompt}")

    def states():
        return {a.get("agent"): a for a in json.loads(mcp.call("list_agents", session=session))}

    names = [name for name, _ in agents]
    answered = set()
    for _ in range(timeout):
        now = states()
        for name in names:
            agent = now.get(name, {})
            if agent.get("state") != "waiting":
                answered.discard(name)  # it went on: its next question is new
            elif name not in answered:
                # A real lead would decide from what it asks; this one says yes.
                mcp.call("answer_agent", session=session, agent=name, text="1")
                answered.add(name)
                say(f"{name} asked {agent.get('because')!r}: answered 1")
        if all(now.get(name, {}).get("state") in ("done", "failed") for name in names):
            break
        try:
            mcp.call("wait_for", session=session, timeout_ms=1000)
        except RuntimeError:
            pass  # a screen that never settles (a spinner): look again
    else:
        say("timed out waiting for the agents")
    if heard is not None:
        text = mcp.call("read_pane", session=session, pane=heard, scrollback=200)
        said = [line for line in text.splitlines() if re.search(r" exit \d+\s*$", line)]
        say("heard over the nodes' channels: " + ("; ".join(said) or "nothing"))
    failed = []
    for name in names:
        result = json.loads(mcp.call("agent_result", session=session, agent=name))
        agent = result.get("agent", {})
        state = agent.get("state")
        if state != "done":
            failed.append(name)
        say(f"{name} {state} after {agent.get('running_s')}s (exit {agent.get('exit_code')}):\n"
            + (result.get("output") or "").rstrip())
    return failed


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("tasks", nargs="*", help="NAME=COMMAND, a worker a task")
    parser.add_argument("--imux", default="imux", help="the imux program")
    parser.add_argument("--session", default="crew")
    parser.add_argument("--cwd", default=os.getcwd())
    parser.add_argument("--timeout", type=int, default=600, help="seconds to wait for a worker")
    parser.add_argument("--agent", help="an agent CLI to spawn too (claude, codex, aider, gemini, a profile)")
    parser.add_argument("--prompt", default="say what this repository is, in one line",
                        help="the agent's task, when no --agent-task is given")
    parser.add_argument("--agent-task", action="append", default=[], metavar="NAME=PROMPT",
                        help="an agent a task, all at once (repeat it)")
    parser.add_argument("--agent-args", default="",
                        help="more arguments for the agent CLI, after the prompt (with --agent-in)")
    parser.add_argument("--keep", action="store_true", help="leave the session running")
    parser.add_argument("--compose", help="a compose file: NAME@SERVICE runs in its service")
    parser.add_argument("--agent-in", metavar="SERVICE",
                        help="with --compose: run the --agent CLI in that service, as AGENT {prompt}")
    parser.add_argument("--waiting", action="append", default=[],
                        help="with --agent-in: text the agent shows when it waits for an answer")
    parser.add_argument("--docker", default="docker",
                        help="the docker program (default docker)")
    parser.add_argument("--profile", action="append", default=[],
                        help="a compose profile to bring up too (agents: the claude service)")
    parser.add_argument("--token-file", help="a file holding CLAUDE_CODE_OAUTH_TOKEN for the containers")
    parser.add_argument("--cluster", metavar="DIR",
                        help="a cluster's folder (make cluster: target/cluster): the crew runs in its "
                             "host session, NAME@NODE=COMMAND on that node over the mesh")
    args = parser.parse_args()
    if args.cluster:
        args.cluster = os.path.abspath(args.cluster)
        if args.session == "crew":
            args.session = "cluster"
    if args.token_file:
        # Into compose's environment only: never printed, never a file.
        with open(os.path.expanduser(args.token_file)) as token:
            os.environ["CLAUDE_CODE_OAUTH_TOKEN"] = token.read().strip()
    if args.compose:
        args.compose = os.path.abspath(args.compose)
    compose = shlex.split(args.docker) + ["compose", "-f", args.compose or ""] \
        + [word for profile in args.profile for word in ("--profile", profile)]
    tasks = [
        (name, on_node(name, where, command, args.cluster, mesh_program(args.imux)), True)
        if args.cluster and where
        else (name, in_container(where, command, args.cwd, args.compose, args.docker), False)
        for name, where, command in map(parse_task, args.tasks or DEFAULT_TASKS)
    ]
    if args.compose:
        say(f"bringing up {args.compose}")
        subprocess.run(compose + ["up", "-d", "--wait"], check=True)
    mcp = Mcp([args.imux, "mcp"])
    opened = []
    try:
        imux = shutil.which(args.imux) or args.imux
        opened, failed = run_crew(mcp, args.session, tasks, args.cwd, args.timeout,
                                  joined=bool(args.cluster), imux=os.path.abspath(imux))
        if args.agent:
            command = None
            if args.agent_in:
                if not args.compose:
                    sys.exit("--agent-in needs --compose")
                command = compose + ["exec", "-it", args.agent_in, args.agent, "{prompt}"] \
                    + shlex.split(args.agent_args)
            agents = [task.split("=", 1) for task in args.agent_task] or [["helper", args.prompt]]
            if any(len(agent) != 2 for agent in agents):
                sys.exit("an agent task is NAME=PROMPT")
            # On a cluster, NAME@NODE=PROMPT: the agent in that node.
            commands = {}
            if args.cluster:
                mesh = mesh_program(args.imux)
                for agent in agents:
                    name, _, node = agent[0].partition("@")
                    if node:
                        agent[0] = name
                        commands[name] = agent_on_node(name, node, args.agent,
                                                       shlex.split(args.agent_args),
                                                       args.cluster, mesh)
            failed += run_agents(mcp, args.session, agents, args.cwd, args.timeout,
                                 cli=args.agent, command=command, waiting=args.waiting,
                                 commands=commands)
        say("all passed" if not failed else f"failed: {', '.join(failed)}")
    finally:
        if args.keep:
            pass
        elif args.cluster:
            # The cluster's session is not the crew's: only its panes go.
            for pane in opened:
                try:
                    mcp.call("close_pane", session=args.session, pane=pane)
                except RuntimeError:
                    pass
        else:
            try:
                mcp.call("kill_session", session=args.session, layout="forget")
            except RuntimeError:
                pass  # it never started
            if args.compose:
                subprocess.run(compose + ["down", "-t", "1"], check=False)
        mcp.close()
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
