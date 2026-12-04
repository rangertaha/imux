---
title: "U9: agents across machines"
---

# U9: agents orchestrating agents across machines

```mermaid
flowchart TB
  orch[an orchestrating agent: imux mcp] --> local[imux-agents here]
  local -->|"agent.spawn {node: web1}"| r1[an agent CLI on web1, in a pane]
  local -->|"agent.spawn {node: laptop}"| r2[an agent CLI on laptop, over the mesh]
  plan[imux-dag plan: tasks with node =] --> r3[tasks on build servers]
  r1 & r2 & r3 -.->|every one a pane you watch| you[you]
```

An agent or a plan reaches other machines the way the fleet does: a
task with `node = "web1"` runs there, and `agent.spawn` with
`"node": "web1"` starts the agent CLI on that machine, in a pane here you
watch and can answer. A mesh node is reached by `imux-mesh run`, with
the role its peer gives you and every request in its audit log.

```toml
[task.migrate]
run = "./migrate.sh"
node = "db1"
```

Read more: [U3](u3-fleet.md), [U4](u4-agents.md), [the mesh](../mesh.md).
