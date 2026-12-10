---
title: Development
---

# Development

The workspace's crates, in `crates/`. **ctm**, the component tile
manager, is the framework imux is built on; the rest is imux, its kernel
and the extensions that join it ([architecture](architecture.md)).

| crate          | what it is                                                       |
|----------------|------------------------------------------------------------------|
| `ctm-core`     | the tree, commands, keys, vim-grammar keymaps, i3 config, usage   |
| `ctm`          | the manager, the `Component` trait, the chrome, the weights      |
| `ctm-app`      | the terminal loop, signals, clipboard                            |
| `ctm-data`     | background feeds and the loop's waker                            |
| `ctm-widgets`  | widgets to build panes from                                      |
| `imux`         | the server, the client, terminal panes, the CLI, `imux mcp`      |
| `imux-kernel`  | the message router between a session and its services            |
| `imux dag`     | a DAG of tasks, a pane each                                      |
| `imux agents`  | AI agents in panes, in worktrees                                 |
| `imux fleet`   | servers over SSH, commands across tagged nodes                   |
| `imux mesh`    | sessions on many machines, over libp2p                           |
| `imux store`   | history, metrics, spans and the audit log, in SurrealDB          |
| `imux search`  | panes' output searched by meaning                                |

## Tasks

`make help` lists the tasks: `make check` runs format, clippy
and the tests as CI does, and checks `make help`'s line widths (CI adds
the BSD, token, recordings, performance and licence jobs), `make run` kills session `dev` if it runs and
starts it again from a debug build, its layout kept (`SESSION=name` for
another, `ARGS=--fresh` to drop the layout too; `make attach` to join it
as it is; run from a terminal outside imux, as it ends the session it
restarts), `make install` puts a release build in `~/.local/bin`.
`docs/ui-tutorial.rst` builds a small ctm application a step at a time;
`make example NAME=tutorial-1` runs its first step.

## Status

What is built, and what changed when, is the git history (`git log`):
each commit says what it does. The guides describe imux as it is now;
[usage](usage.md) is the place to start.
