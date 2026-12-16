# Use cases

What imux is for, one page each: a diagram first, then how, then where
to read more. Each is an extension on the [contracts](../architecture.md)
the core keeps.

| | Use case | Built with |
|---|---|---|
| U1 | [A DAG of tasks, each in a pane](u1-dag.md) | `imux dag` |
| U2 | [Streams between tasks: pipes, filters, fan-in](u2-streams.md) | `imux dag` pipes, pane streams |
| U3 | [A fleet: panes on hundreds of machines](u3-fleet.md) | `imux fleet`, `imux mesh` |
| U4 | [An AI agent running sub-agents in panes](u4-agents.md) | `imux agents`, `imux mcp` |
| U5 | [One command across tagged servers, as cards](u5-fleet-run.md) | `imux fleet` |
| U6 | [Logs of many services, and messages to every node](u6-logs-and-messages.md) | streams, `imux mesh` events |
| U7 | [Rollouts with a person's approval](u7-approval.md) | `imux dag` |
| U8 | [Pods, hosts and cloud inventories as panes](u8-sources.md) | `imux fleet` sources |
| U9 | [Agents orchestrating agents across machines](u9-agents-across-machines.md) | agents + fleet + mesh |
| U10 | [A remote machine's files and services, here](u10-remote-dev.md) | `imux cp`, `imux forward` |

What people already use multiplexers for (sessions that outlive the
terminal, restoring layouts, parallel AI agents, pairing, scripting),
and how imux serves each and where it falls short:
[use cases in the wild](in-the-wild.md).

```{toctree}
:hidden:

U1 DAG <u1-dag>
U2 Streams <u2-streams>
U3 Fleet <u3-fleet>
U4 Agents <u4-agents>
U5 Fleet run <u5-fleet-run>
U6 Logs <u6-logs-and-messages>
U7 Approval <u7-approval>
U8 Sources <u8-sources>
U9 Remote agents <u9-agents-across-machines>
U10 Remote dev <u10-remote-dev>
In the wild <in-the-wild>
```
