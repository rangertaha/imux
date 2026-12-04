---
title: The video, storyboarded
---

# The video: a tour of imux, storyboarded

A tour for YouTube, about twelve minutes, one use case a scene. Each
scene's screen is a scripted recording (`docs/casts/record.py`, played
or captured at 100×28), so it is made again when imux changes; the
narration is written here, to be read over it. The owner records the
voice and posts it, linking the repository.

| # | Scene | On screen | Recording | Length |
|---|---|---|---|---|
| 1 | What imux is | three terminals tiled, tabbed, a second workspace | `tiling` | 0:45 |
| 2 | Sessions that outlive you | detach, `imux ls`, attach from another terminal | (to record: `sessions`) | 0:45 |
| 3 | A plan of tasks (U1) | `imux-dag examples/dag/demo.toml`: cards filling in | `dag` | 1:15 |
| 4 | Streams (U2) | a pane's output filtered by another | `streams` | 1:00 |
| 5 | Approval (U7) | a rollout stopping at "Deploy to production?" | (to record: `approve`) | 0:45 |
| 6 | Agents in panes (U4) | Claude spawning two agents; one waits for you | (to record by hand: needs an agent CLI) | 2:00 |
| 7 | A fleet (U3, U5, U8) | `:fleet run tag:web uptime` as cards | (to record: needs hosts) | 1:30 |
| 8 | The mesh (U3, U6, U9) | `:mesh` tree, a remote pane streamed, `mesh.say` | (to record: two sessions, as the e2e test) | 2:00 |
| 9 | Trust (PKI) | `ca init`, `ca sign`, `login`, a revoked laptop dropped | (to record: commands only) | 1:15 |
| 10 | Extending it | `docs/extending.md`, a Python extension drawing a feed pane | (to record: `examples/extensions/board.py`) | 0:45 |

## Narration

1. **What imux is.** "imux is a terminal multiplexer that tiles like i3:
   workspaces, splits, tabs and stacks, every pane a terminal. Alt and
   Return opens one; Alt and the arrows of vim move between them."
2. **Sessions.** "Like tmux, a session lives on when you detach, and you
   attach from anywhere: your work is where you left it."
3. **Plans.** "A plan is a TOML file of tasks and what each needs. imux-dag
   runs each in a pane as soon as it can, as many at once as you allow;
   every task is a terminal you can watch, scroll and type into."
4. **Streams.** "Every pane's output, input and events are streams any
   program can read or write. Here one pane counts, and another reads its
   output and keeps the lines with a five. Plans pipe tasks together the
   same way, and nothing is lost: they start at a gate."
5. **Approval.** "A rollout can wait for a person: the question is a pane,
   y runs the deployment, n stops what needs it."
6. **Agents.** "An AI agent drives other agents through imux's MCP server:
   each runs in a pane and a git worktree of its own. You watch them all,
   and the questions that matter, a push or an rm, wait for you."
7. **The fleet.** "Machines come in the way you reach them already: SSH,
   kubectl, docker, or any inventory. One command across your web servers
   is a deck of panes, their exit codes summed up on the bar."
8. **The mesh.** "For fleets too big for SSH, or behind NAT, imux nodes
   talk over libp2p. A node lets in only the peers it names, checks every
   request against the peer's role, and audits it. Here, hundreds of
   nodes as a tree, a pane on another machine streamed here, and a
   message to every node's bar."
9. **Trust.** "For many people and machines, a fleet CA, its key on a
   YubiKey, signs nodes and people. A laptop logs in for eight hours;
   revoke a person and every session of theirs is dropped, everywhere."
10. **Extending.** "Everything after the core is an extension: a program
    in any language speaking a few JSON lines. The docs have the whole
    contract. imux is MIT or Apache-2.0: come build on it."

## Making it

- The recordings marked "to record" become scenarios in `record.py` as
  they can run unattended (`sessions`, `approve`, `mesh` with two local
  sessions, `pki`); agents and real hosts are recorded by hand.
- Captures: play each cast at 100×28 in a clean terminal (asciinema-player
  or `agg` to a GIF), or record the screen while `record.py` runs.
- Text on screen, in the scene's corner: the use case's number and name,
  as the site's pages have them.
