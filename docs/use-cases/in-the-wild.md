# Use cases in the wild, and how imux fits

What people use terminal multiplexers for today, gathered from
practitioners' write-ups and tool READMEs (December 2026), and how imux
serves each: what is there, and what is missing. The other use-case
pages (U1 to U9) are what imux adds beyond these.

| Use case | What people do today | In imux | Gaps |
|---|---|---|---|
| **Work that outlives the terminal**: SSH drops, long jobs, a closed laptop | tmux or screen on the server; `nohup` | Sessions are servers: `imux new -s job -d -- ./long.sh`, attach from anywhere; `imux server` under systemd ([platforms](../platforms.md#as-a-service)) | imux is not preinstalled on servers as tmux is: a release archive or `cargo install` first |
| **Coming back to a layout** after a reboot or a crash | tmux-resurrect and tmux-continuum plugins | Built in: a stopped session's layout, programs and directories are saved as they change and brought back by `imux new -s NAME` ([usage](../guide/sessions.md#sessions-and-layouts)) | A program's own state (vim's buffers) comes back only if the program keeps it |
| **Parallel AI coding agents**: a task, a branch, a worktree, a terminal each, with a live status board | tmux plus scripts or wrappers (claude-squad, workmux, dmux, Agent of Empires) | `imux agents`: an agent a pane and a worktree each, its state (working, waiting for an answer, waiting for a person) on screen, answered from outside; `imux mcp` for an agent to drive panes ([extensions](../services.md#agents-imux-agents), [MCP](../mcp.md)) | Coordination between agents: now `imux pub` and `imux sub` give them a channel (`imux pub agents.contract "…"`, `imux sub 'agents.*'`), without a lead-agent protocol yet |
| **Pairing and watching**: two people, one session | two tmux clients on one socket, loosened permissions; tmate | Several clients at once, each its own view or following another's (`:view follow`), read-only attach (`imux attach -r`); across machines the mesh, with roles and certificates ([mesh](../mesh.md)) | Sharing with another local user still means the socket's permissions |
| **Learning it without a cheat sheet** | zellij's hint bar; tmux's `C-b ?` | One menu (`M` on the bar, a right-click) that says each item's key and command as you pick it, a which-key panel, help (`?`, or the leader's `?`), COMMAND with single letters; `/` in the menu searches every item, a start hint greets a new session (`hints on`), and `:tour` teaches five keys a step at a time ([one menu, made to teach](../key-design.md#one-menu-made-to-teach)) | |
| **Scripts that drive panes** without assuming the active one | `tmux send-keys -t`, `capture-pane`, `pipe-pane` | `imux send-keys`, `capture`, `open`, `-p` for any pane; each pane's streams (`output`, `input`, `events`, channels) and the kernel's API ([streams](../streams.md), [extending](../extending.md)) | |
| **Nested sessions**: a multiplexer on a server inside one on a laptop | prefix keys clash; send-prefix | `imux` refuses to nest by accident; `:host switch NAME` moves this client to another session instead; `$mod` can be a prefix (`set $mod Ctrl+a`) for the outer one | |
| **A dashboard of many hosts or services** | a tmux window a host, `synchronize-panes` | `imux fleet` (a command across tagged hosts, as cards), streams from many services ([U3](u3-fleet.md), [U5](u5-fleet-run.md), [U6](u6-logs-and-messages.md)) | |

## Sources

* Parallel agents with worktrees and tmux:
  [workmux](https://github.com/raine/workmux),
  [claude-squad](https://dev.to/stevengonsalvez/claude-squad-run-multiple-ai-agents-in-parallel-without-the-mess-1hfl),
  [keeping parallel agents from colliding](https://dev.to/sahil_kat/how-to-keep-parallel-coding-agents-from-stepping-on-each-other-e5g),
  [the concrete pattern](https://dev.to/dublecc/parallel-ai-agent-workflows-with-git-worktrees-the-concrete-pattern-59lp),
  [Agent of Empires](https://betterstack.com/community/guides/ai/agent-of-empires/)
* Why people use multiplexers:
  [tmux vs zellij](https://jonathansblog.co.uk/tmux-vs-zellij-which-terminal-multiplexer-to-use),
  [multiplexers worth trying](https://itsfoss.com/terminal-multiplexers/),
  [Herdr vs tmux vs Zellij](https://flaviocopes.com/herdr-vs-tmux-zellij.md)
* tmux's pain points and pairing:
  [common pain points](https://hoop.dev/blog/common-tmux-pain-points-and-how-to-overcome-them),
  [10 tmux tips](https://www.sitepoint.com/10-killer-tmux-tips/),
  [local and nested remote sessions](https://medium.freecodecamp.org/tmux-in-practice-local-and-nested-remote-tmux-sessions-4f7ba5db8795),
  [sharing a session](https://www.oreilly.com/library/view/remote-pairing/9781941222348/f_0021.html)
