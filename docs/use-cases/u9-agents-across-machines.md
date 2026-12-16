# U9: agents orchestrating agents across machines

![Agents on many machines, all in panes](../diagrams/use-case-u9-agents-across-machines.svg)

An agent or a plan reaches other machines the way the fleet does: a
task with `node = "web1"` runs there, and `agent.spawn` with
`"node": "web1"` starts the agent CLI on that machine, in a pane here you
watch and can answer. A mesh node is reached by `imux mesh run`, with
the role its peer gives you and every request in its audit log.

```toml
[task.migrate]
run = "./migrate.sh"
node = "db1"
```

Read more: [U3](u3-fleet.md), [U4](u4-agents.md), [the mesh](../mesh.md).
