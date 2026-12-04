---
title: "U4: agents in panes"
---

# U4: an AI agent running sub-agents in panes

```mermaid
sequenceDiagram
  participant You
  participant Claude as Claude (imux mcp)
  participant Agents as imux-agents
  participant Pane as a pane: an agent CLI
  You->>Claude: refactor the parser, test it
  Claude->>Agents: spawn_agent(prompt, worktree)
  Agents->>Pane: claude "…" in its own git worktree
  Pane-->>Agents: waiting: "Do you want to…"
  Agents-->>Claude: list_agents: waiting
  Claude->>Agents: answer_agent("1")
  Pane-->>Agents: done
  Claude->>Agents: agent_result: output, diff
  Note over You,Pane: every agent is a pane you watch; some questions only you may answer
```

`imux-agents` runs agent CLIs (Claude, Codex, Aider, Gemini, any) in
panes, each in a worktree of its own, and gives an orchestrating agent
MCP tools to drive them: `spawn_agent`, `list_agents`, `read_agent`,
`answer_agent`, `stop_agent`, `agent_result`. Questions that matter
(`git push`, `rm -rf`, your own patterns) are escalated to you; an
orchestrator's answer to them is refused.

```toml
# ~/.config/imux/agents.toml
max_agents = 4
time_budget = "30m"
[[escalate]]
when = "kubectl apply"
```

<div class="cast" data-src="../casts/agents.cast"></div>

Two agents spawned and answered through the API an orchestrator uses
(here typed; through MCP, the same calls). The agent CLI is a stand-in,
a shell script that asks as agent CLIs ask, so the recording runs
unattended: the edit's question is answered, the `git push` one is
refused to anyone but a person, and the bar counts them.

Read more: [README: Agents](https://github.com/rangertaha/imux#agents-imux-agents),
[README: AI agents (MCP)](https://github.com/rangertaha/imux#ai-agents-mcp).
