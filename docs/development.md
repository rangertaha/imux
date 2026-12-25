# Development

The workspace's crates, in `crates/`: imux, its kernel and the
extensions that join it ([architecture](architecture.md)). The framework
imux draws with, [i3tui](https://rangertaha.github.io/i3tui/), is a repository of its
own, checked out beside this one: `Cargo.toml` takes it from `../i3tui`.

| crate          | what it is                                                       |
|----------------|------------------------------------------------------------------|
| `imux`         | the server, the client, terminal panes, the CLI, `imux mcp`      |
| `imux-kernel`  | the message router between a session and its services            |
| `imux dag`     | a DAG of tasks, a pane each                                      |
| `imux agents`  | AI agents in panes, in worktrees                                 |
| `imux fleet`   | servers over SSH, commands across tagged nodes                   |
| `imux mesh`    | sessions on many machines, over WireGuard                        |
| `imux store`   | history, metrics, spans and the audit log, in SQLite             |
| `imux search`  | panes' output searched by meaning                                |

## Tasks

`make help` lists the tasks: `make check` runs format, clippy
and the tests as CI does, and checks `make help`'s line widths (CI adds
the BSD, token, recordings, performance and licence jobs), `make run` kills session `dev` if it runs and
starts it again from a debug build, its layout kept (`SESSION=name` for
another, `ARGS=--fresh` to drop the layout too; `make attach` to join it
as it is; run from a terminal outside imux, as it ends the session it
restarts), `make install` puts a release build in `~/.local/bin`.

## Status

What is built, and what changed when, is the git history (`git log`):
each commit says what it does. The guides describe imux as it is now;
[usage](usage.md) is the place to start.
