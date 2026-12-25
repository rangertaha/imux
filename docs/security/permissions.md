# Permissions

Beyond a caller's [role](roles.md), each feature that reaches into a
machine asks that machine's own leave first. Each starts as nothing:
what is not listed is refused.

| feature | the node allows it with | role, unless said |
|---|---|---|
| [File transfer](../mesh-files.md) (`imux cp`) | `[files] folders`: the folders it shares, and `most`, the most one transfer brings | `admin` |
| [Port forwarding](../mesh-ports.md) (`imux forward`) | `[forward] allow`: the addresses a peer may reach | `admin` |
| Reverse forwarding (`imux forward -R`) | `[forward] listen`: the ports a peer may open | `admin` |
| Commands a peer opens | a peer's `open` patterns | its role |
| A peer's sessions | a peer's `sessions` | its role |
| Changing the fleet's inventory | always (`imux fleet add`, `tag`, `remove`) | `admin` |
| Typing into a pane over the mesh | the peer's `typing` rate | `operator` |

Every transfer, forward and refusal goes into the node's audit log, kept
in imux's encrypted database (`imux mesh audit`).

## Agents

An agent CLI run by `imux agents` asks two kinds of question. Those any
answer may settle, an orchestrating agent may answer. Those waiting for
a person are yours alone: an orchestrator's answer is refused. Budgets
of time and tokens stop an agent that goes too far ([agents](../agents.md)).

## What imux keeps

The input history keeps what you typed, passwords at a prompt included,
for 30 days (the store's `--input-days`), in the store's database, a
folder only you can open (`0700`). Nothing of it leaves the machine
except to a mesh peer that is an admin. `input-history off` in the
config stops it ([input history](../guide/input-history.md)).
