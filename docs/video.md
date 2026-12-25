# The video: a tour of imux, storyboarded

A tour for YouTube, about twelve minutes, one use case a scene. Each
scene's screen is a scripted recording (`docs/casts/record.py`, played
or captured at 100×28), so it is made again when imux changes; the
narration is written here, to be read over it. The owner records the
voice and posts it, linking the repository.

| # | Scene | On screen | Recording | Length |
|---|---|---|---|---|
| 1 | What imux is | three terminals tiled, tabbed, a second workspace | `tiling` | 0:45 |
| 2 | Sessions that outlive you | detach, `imux ls`, attach from another terminal | `sessions` | 0:45 |
| 3 | A plan of tasks (U1) | `imux dag examples/dag/demo.toml`: cards filling in | `dag` | 1:15 |
| 4 | Streams (U2) | a pane's output filtered by another | `streams` | 1:00 |
| 5 | Approval (U7) | a rollout stopping at "Deploy to production?" | `approve` | 0:45 |
| 6 | Agents in panes (U4) | Claude spawning two agents; one waits for you | `agents` (a stand-in CLI; by hand with a real one) | 2:00 |
| 7 | A fleet (U3, U5, U8) | `:fleet run tag:lab uptime` as cards | `fleet` (its nodes over the mesh) | 1:30 |
| 8 | The mesh (U3, U6, U9) | `:mesh` tree, a remote pane streamed | `mesh` | 2:00 |
| 9 | Trust (PKI) | `ca init`, `ca sign`, `login` | `pki` | 1:15 |
| 10 | Extending it | `docs/extending.md`, a Python extension drawing a feed pane | `extending` | 0:45 |
| 11 | A trading desk (FDC3) | six tables on two workspaces: a row picked in one, the others on it | `markets` (at 130×34) | 1:00 |
| 12 | A cluster in containers | `:mesh` over three nodes, `crew.*` heard, a node stopped and back | `cluster` (at 130×34; `make cluster-cast`) | 1:15 |

## Narration

1. **What imux is.** "imux is a terminal multiplexer that tiles like i3:
   workspaces, splits, tabs and stacks, every pane a terminal. Alt and
   Return opens one; Alt and the arrows of vim move between them."
2. **Sessions.** "Like tmux, a session lives on when you detach, and you
   attach from anywhere: your work is where you left it."
3. **Plans.** "A plan is a TOML file of tasks and what each needs. imux dag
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
   talk over WireGuard. A node lets in only the peers it names, checks every
   request against the peer's role, and audits it. Here, the nodes as a
   tree, and a pane on another machine streamed here."
9. **Trust.** "For many people and machines, a fleet CA, its key on a
   YubiKey, signs nodes and people. A laptop logs in for eight hours;
   revoke a person and every session of theirs is dropped, everywhere."
10. **Extending.** "Everything after the core is an extension: a program
    in any language speaking a few JSON lines. The docs have the whole
    contract. imux is free software, GPL: come build on it."
11. **A trading desk.** "Tables are panes a program fills with JSON lines.
    On an FDC3 channel they follow each other: pick Microsoft in the
    equities, and the order book, the trades, the positions, the
    fundamentals and the news all go to it, on the other workspace too."
12. **A cluster.** "Three imux sessions in containers join the one on
    this machine over the mesh. Each says hello on a channel; a command
    runs in each; stop one, and it leaves the tree at once, and comes back
    when it starts."

## The README's tour

The minute at the top of the README (`docs/casts/tour.svg`) is a
recording like the book's: the `tour` scenario of `docs/casts/record.py`
drives an imux session in a detached tmux, and every frame is drawn as
the screenshots are, into one SVG that plays itself. Make it again
after a change to how imux looks:

```
cargo build -p imux
python3 docs/casts/record.py target/debug tour
```

## Making it

- Every scene is a scenario of `record.py` (`make casts`); the agents'
  uses a stand-in CLI there. With real Claude Code agents, the video's
  is recorded with OBS by `docs/video/record.py` (`make video
  SCENE=agents`): a terminal window on the display, OBS with a profile of
  its own (the person's settings put back), cut to an MP4,
  `docs/video/agents.mp4`, that the agents page plays (the one video the
  docs hold; every other image is an SVG). It needs an unlocked X11
  display, OBS, qterminal, tmux, xdotool and ffmpeg, and Claude Code
  signed in; `NO_OBS=1` rehearses the scene in a detached tmux, nothing
  shown or recorded.
- Captures: each recording's SVG (`docs/casts/NAME.svg`), or record the
  screen while `record.py` runs.
- Text on screen, in the scene's corner: the use case's number and name,
  as the site's pages have them.
