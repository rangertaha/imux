# AI agents in imux

imux and AI agents meet two ways, and they work together.

**An agent drives imux.** `imux mcp` is a [Model Context
Protocol](https://modelcontextprotocol.io) server: Claude Code, or any
MCP client, starts sessions, opens panes, runs commands and reads what
they print, in sessions you attach to and watch. Nothing it does is
hidden from you: it works in panes, and `imux attach -t NAME -r` shows
them live, read-only.

```sh
claude mcp add imux -- imux mcp
```

**imux runs agents.** `imux agents` starts agent CLIs (Claude Code,
Codex and others) in panes, each in a git worktree of its own. It reads
each one's screen to know its state (working, waiting for an answer,
waiting for you, done, failed), and holds each to a time budget, and
Claude Code's to a token budget too. One agent can run others this way: it starts them, answers
their questions, and reads their results and diffs, while you watch
every one.

![Claude starts an agent in a pane, answers its question and reads its result](diagrams/use-case-u4-agents.svg)

## Where to go next

- [The MCP server](mcp.md): connecting an agent, and how it runs
  commands and waits for output.
- [Agents](agents.md): running agent CLIs in panes, their states,
  worktrees and budgets.
- [Crews](agent-crews.md): a lead agent handing out work to many, in
  containers and across a cluster.
- [MCP tools](reference/mcp-tools.md): every tool an agent can call.
- Use cases: [sub-agents in panes](use-cases/u4-agents.md) and [agents
  across machines](use-cases/u9-agents-across-machines.md).

## You stay in charge

- Every agent is a pane: you see what it does as it does it.
- An agent waiting for a person is answered only by you; an
  orchestrator's answer to it is refused.
- Budgets stop an agent that runs too long or spends too many tokens,
  and a total budget stops them all.
- `imux mcp` reaches the session through its socket, so an agent there
  acts as you; across machines it is held to its node's role
  ([Security](security/index.md)).

```{toctree}
:hidden:

MCP server <mcp>
Agents <agents>
MCP tools <reference/mcp-tools>
Crews <agent-crews>
```
