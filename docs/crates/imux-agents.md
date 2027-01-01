# imux-agents

`imux-agents` runs AI agent CLIs (claude, codex, aider, gemini, or any
program) in imux panes. Each agent gets a pane of its own and, in a git
repository, a worktree and a branch of its own. The extension watches
each agent's screen and says what state it is in: working, waiting for
an answer, waiting for a person, done or failed. It answers what the
settings allow, stops agents that run past their time budget, and
collects each one's output and diff.

It is one of imux's own extensions, compiled into the `imux` program as
`imux agents`. It joins a session's kernel as the service `agents` and
provides the `agent.*` methods. You watch the agents in their panes;
another agent drives them through `imux mcp`
([use case U4](../use-cases/u4-agents.md), [U9](../use-cases/u9-agents-across-machines.md)).
[extensions.md](../agents.md#agents-imux-agents) has the short
version of this page.

![Callers reach the agents extension; it opens each agent in a pane and a worktree](../diagrams/crate-imux-agents-flow.svg)

## Switching it on

```console
$ imux agents enable      # in every session from now, and this one at once
$ imux agents start       # in this session only, until it ends (-t SESSION: that one)
$ imux agents status      # enabled or not; running or stopped here
$ imux agents logs        # what it wrote
$ imux agents stop
$ imux agents disable
```

These verbs are imux's, the same for every extension
([extensions.md](../services.md#imuxs-own-extensions)). Run with no
verb, `imux agents` is the extension itself, which the session starts:

| flag | what it is |
|---|---|
| `-t`, `--target SESSION` | the session to join; the one this runs in (`IMUX_SESSION`), else `0` |
| `--settings FILE` | the settings; `$XDG_CONFIG_HOME/imux/agents.toml` when left out |
| `--imux PATH` | the imux program (also `IMUX_BIN`); the one beside this, else `imux` on the `PATH` |

The extension runs as an operator. Its manifest is
`~/.config/imux/extensions/agents.toml`, written by `enable`.

## Settings: agents.toml

`~/.config/imux/agents.toml` (or `$XDG_CONFIG_HOME/imux/agents.toml`).
Every field is optional, and an unknown field is an error.

| field | default | what it does |
|---|---|---|
| `max_agents` | `4` | how many agents run at once; a spawn past it is refused |
| `time_budget` | none | how long an agent may run: `90s`, `30m`, `2h`, or seconds. Past it the agent gets Ctrl+C at each look, and its pane is closed 5 s later if its program has not ended. It fails, `because` "over its time budget". |
| `token_budget` | none | the most tokens an agent may use; past it, it is stopped as past its time |
| `total_token_budget` | none | the most all the agents may use together, those ended and removed too |
| `worktrees` | `true` | each agent in a git worktree of its own, where the folder is in a repository |
| `[profile.NAME]` | the built-in ones | how to start a CLI and see it waiting (below) |
| `[[auto]]` | none | an answer typed without asking anyone |
| `[[escalate]]` | none | text that only a person may answer, added to the built-in floor |

```toml
max_agents = 4
time_budget = "30m"
worktrees = true

[profile.mine]
command = ["my-agent", "--task", "{prompt}"]
waiting = ["ready>"]

[[auto]]
when = "Trust this folder"
answer = "1"

[[escalate]]
when = "DROP TABLE"
```

The file is refused when `time_budget` does not read as a duration,
when an `[[auto]]` has an empty `when`, or when a profile's `waiting`
holds an empty phrase. An empty phrase is in every line, so it would
answer every quiet screen.

### Profiles

A profile says how to start a CLI and what its screen shows when it
waits for an answer.

| field | what it is |
|---|---|
| `command` | the words to run; `{prompt}` is replaced by the prompt |
| `waiting` | text on the last lines of its screen when it waits for an answer |

A profile in the settings wins over a built-in one of the same name.
The built-in profiles:

| name | command | waiting |
|---|---|---|
| `claude` | `claude -- {prompt}` | `Do you want`, `❯ 1.`, `(y/n)`, `Esc to cancel`, `Press Enter` |
| `codex` | `codex -- {prompt}` | `Allow`, `(y/n)`, `approve`, `▌` |
| `aider` | `aider --message={prompt}` | `(Y)es/(N)o`, `> ` |
| `gemini` | `gemini --prompt-interactive={prompt}` | `Allow`, `(y/n)`, `Apply` |

The prompt always goes after `--` or as a flag's `=` value, so a prompt
that starts with `-` is never read as a flag. Extra arguments
(`agent.spawn`'s `args`, such as `["--max-turns", "20"]`) go just
before the prompt's place: before the `--`, or before the flag the
prompt is the value of. With no prompt, the prompt word goes, and so
does a `--` before it; a flag before it stays. Some examples, from the
crate's tests:

| profile command | prompt | args | runs |
|---|---|---|---|
| `my-agent --task {prompt}` | `fix` | `--max-turns 20` | `my-agent --max-turns 20 --task fix` |
| `docker exec box -- claude -- {prompt}` | `fix` | `--max-turns 20` | `docker exec box -- claude --max-turns 20 -- fix` |
| `my-agent --verbose {prompt}` | none | none | `my-agent --verbose` |
| `my-agent --task={prompt}` | none | none | `my-agent` |
| `my-agent` | `fix` | `--max-turns 20` | `my-agent --max-turns 20` |

One argument may be at most 128 KiB (Linux's `MAX_ARG_STRLEN`). A
longer prompt is refused before its pane opens: write it to a file and
give a prompt that names the file.

### Answers and escalation

An `[[auto]]` entry has `when` (text on the screen's last lines) and
`answer` (what is typed, then Return). An `[[escalate]]` entry has
`when` only. `git push` and `rm -rf` are always escalated, whatever the
settings say; your own `[[escalate]]` list adds to them.

The check for an escalate phrase is loose on purpose, so it errs toward
asking you:

- it looks at the whole screen, not only the lines near the prompt;
- the phrase's words must be in order in one command (`;`, `&&`, `||`
  and `|` end a command), with other words allowed between them:
  `git -C . push` says `git push`;
- a command wrapped onto up to two more lines is read whole;
- a flag word such as `-rf` is said by the flags after the word before
  it, in any order or apart: `-fr`, `-r -f`, `-R`, `--recursive`,
  `--force`;
- a word is said by its path too (`/bin/rm`, `\rm`), and with a mark
  after it (`password:`);
- a phrase found as written anywhere on the screen counts too
  (`DROP TABLE users;`).

So `rm -R --force build`, `/usr/bin/git push` and `cd x && git push`
all wait for a person; `rm -r build` and `git pull` do not.

## Agent states

![An agent works, waits for an answer or a person, and ends done or failed](../diagrams/crate-imux-agents-states.svg)

The extension looks at every running agent every 0.5 s: its pane's
status, how long it has been quiet, and its screen as text.

| state | when |
|---|---|
| `working` | writing or thinking, or quiet for less than 1.5 s |
| `waiting` | quiet for 1.5 s with a prompt at the bottom of its screen; an answer may be given |
| `needs-person` | a prompt, and an escalate phrase anywhere on the screen; only you answer it |
| `done` | its program ended with exit code 0 |
| `failed` | its program ended with any other code, its pane closed, or it ran past its time budget |

A prompt is found in this order: an `[[auto]]` phrase, a phrase of the
profile's `waiting`, else a last line that ends in `?`, `(y/n)`, `> ` or
`>`. A prompt counts only while it is at the bottom of the screen: at
most one line below it may be something other than the prompt's own
options, borders or hints. A prompt the agent went past is not asked
again.

An `[[auto]]` answer is typed once for a given screen. Every change of
state is published as an event, and an agent that needs a person posts
a notice with its pane: `claude-3 needs you: …`.

## Methods

The extension provides these on the session's kernel. `agent.list`,
`agent.read` and `agent.result` need a viewer; the rest need an
operator. Call them with `imux call`, a service, or the MCP tools.

| method | parameters | answer |
|---|---|---|
| `agent.spawn` | `prompt`, `cli`, `command`, `waiting`, `args`, `cwd`, `node`, `name`, `worktree` | `{agent, pane, worktree}`, with `warning` when its command has no `{prompt}` and a prompt was given |
| `agent.list` | none | a list of agents (below) |
| `agent.read` | `agent`, `scrollback` (default 200) | what its pane shows, as `pane.read` answers |
| `agent.answer` | `agent`, `text`, `enter` (default true) | `{agent}`; an error once it has ended |
| `agent.stop` | `agent` | `{agent}`; Ctrl+C sent to its pane, nothing once it has ended |
| `agent.result` | `agent` | `{agent, output, changes}` |
| `agent.remove` | `agent`, `delete_worktree` | `{agent}`, with `warning` when its worktree could not be removed |
| `command.agent` | the command line's words | `:agent PROMPT` |

### agent.spawn

| parameter | what it is |
|---|---|
| `prompt` | what the agent is to do |
| `cli` | a profile: `claude` (the default), `codex`, `aider`, `gemini`, or one of the settings' |
| `command` | a program of your own instead of a profile; `{prompt}` is replaced, and with none the agent starts without the prompt. Its `cli` is `command` unless named. |
| `waiting` | with `command`: text on its last lines when it waits |
| `args` | more arguments for the CLI, put before the prompt's place |
| `cwd` | the repository or folder it works in; the extension's own folder when left out |
| `node` | a node of the fleet's inventory (`fleet.toml`) to run it on; no worktree there, and `worktree: true` with it is an error |
| `name` | its name; `CLI-N` (`claude-3`) when left out |
| `worktree` | `true` or `false`; the settings' `worktrees` when left out |

A name is letters, digits, `-`, `_` and `.`, at most 64 characters, not
starting with `.` or `-`, not ending with `.` or `.lock`, and without
`..`: it is used as a folder's name and a branch's.

With a worktree, the agent works in
`$XDG_STATE_HOME/imux/worktrees/REPO/NAME`, on a new branch
`imux/agent/NAME` made from `HEAD`. A worktree asked for that cannot be
made is an error; by the settings alone, one is made only where `cwd` is
in a repository. An unnamed agent whose branch is left from an earlier
run takes the next number.

The agent's pane is titled `agent NAME` (`agent NAME on NODE` on another
machine), and its program sees `IMUX_AGENT=NAME`. The pane opens at a
gate: the extension starts reading its output first, then lets the
program run, so the transcript holds everything from the first byte.

```console
$ imux call agent.spawn '{"prompt": "make the tests pass", "cwd": "/home/me/src/app"}'
$ imux call agent.spawn '{"cli": "codex", "prompt": "add a --json flag", "name": "json-flag"}'
$ imux call agent.spawn '{"command": ["my-agent", "--task", "{prompt}"], "waiting": ["ready>"], "prompt": "fix it"}'
```

### agent.list

Each agent as a record:

| field | what it is |
|---|---|
| `agent` | its name |
| `cli` | its profile, or `command` |
| `pane` | its pane |
| `state` | `working`, `waiting`, `needs-person`, `done`, `failed` |
| `because` | what on its screen decided the state (the prompt, the escalate phrase), or `over its time budget` |
| `prompt` | its prompt |
| `worktree` | its worktree's folder, or null |
| `running_s` | seconds since it was spawned (or taken on) |
| `exit_code` | its exit code once it ended, when known |

### agent.answer

Types `text` into the agent's pane, then Return unless `enter` is
false. It is refused when the agent waits for a person, and the screen
is checked again for escalate phrases just before typing, since a look
may be up to 0.5 s old.

```console
$ imux call agent.answer '{"agent": "claude-1", "text": "1"}'
```

### agent.result

| field | what it is |
|---|---|
| `agent` | the agent, as `agent.list` shows it |
| `output` | all it wrote, as text, from its first byte: the newest 256 KiB, whatever its pane's size or scrollback |
| `changes` | with a worktree: `status` (`git status --porcelain`), `stat` (`git diff --stat` from where it began) and `diff` (`git diff` from there, cut at 200,000 bytes); null without one |

### agent.remove

Closes the agent's pane and forgets it. With `"delete_worktree": true`
it also removes the worktree and deletes the branch `imux/agent/NAME`,
so the name can be used again. Without it, both stay for you to merge
or look at.

## The command line

`:agent PROMPT` starts a claude agent on `PROMPT`, in the folder of the
pane it was typed in, and says `agent claude-1 in pane 3`. `:agent` with
no prompt says how to use it.

## MCP tools

`imux mcp` gives these tools, each calling its method
([mcp.md](../mcp.md)):

| tool | method |
|---|---|
| `spawn_agent` | `agent.spawn` |
| `list_agents` | `agent.list` |
| `read_agent` | `agent.read` |
| `answer_agent` | `agent.answer` |
| `stop_agent` | `agent.stop` |
| `agent_result` | `agent.result` |
| `remove_agent` | `agent.remove` |

`session_overview` lists the agents too. Answering, stopping and
removing an agent type into or close its pane, so they are refused
while another agent's command runs, as `type_text` is.

## Events

| topic | data | when |
|---|---|---|
| `agent.spawned` | `{agent, pane}` | an agent started |
| `agent.working`, `agent.waiting`, `agent.needs-person`, `agent.done`, `agent.failed` | `{agent, pane, because}` | its state changed |

An agent stopped by its time budget publishes `agent.failed` with
`because` "over its time budget".

```console
$ imux subscribe 'agent.*'
```

## Its record, and restarts

The extension keeps a record of its agents in imux's encrypted database
(with no keychain, in `$XDG_STATE_HOME/imux/agents/ID.json`), by `ID`, the
session's own id
(`session_id` of `session.metrics`, kept through a rename and with the
saved layout). It holds each agent's pane, title, profile, prompt,
worktree, state and, once it ended, its exit code. It is written when
agents are spawned, change state, end or are removed, and again every
hour while there are agents. With no agents there is no record.

When the extension starts again (`imux agents stop`, then `start`, or
killed), it takes on the agents still in their panes: the pane of the
recorded number, a terminal, with the recorded title. A pane only titled
`agent NAME` is never taken. Each is listed, watched and counted against
`max_agents` as before; its output is kept from then on.

A session brought back after a crash brings its agents' panes back
waiting at their gates. The extension lets those still running run
again, reading their output from the first byte, and closes the panes of
agents recorded as ended, which stay listed as they ended.

A file that does not read is set aside as `ID.json.unreadable` (then
`-2`, `-3` and on), and the extension says so in its log. Other
sessions' records, and those set aside, not written for seven days are
removed when an agents extension starts, unless a live session or a
saved layout still names them. A session renamed while the extension
runs keeps it running (it hears `session.renamed`).

## The library

The crate's library is what the extension is built on; it does not
talk to a session.

| item | what it is |
|---|---|
| `Settings` | `agents.toml`, read by `Settings::read(text)`; `budget()` gives the time budget, `profile(name)` a profile by name, the settings' or a built-in one |
| `Profile` | `command` and `waiting` |
| `Auto`, `Escalate` | an `[[auto]]` and an `[[escalate]]` entry |
| `ESCALATE_ALWAYS` | `["git push", "rm -rf"]` |
| `built_in(name)` | the built-in profile `name` |
| `command(profile, prompt, args)` | the words that start a profile on a prompt, as described above |
| `drops(profile, prompt)` | whether the profile has no place for a prompt given |
| `check_words(run, prompt)` | refuses a word over `MOST_WORD` (128 KiB less one byte) |
| `duration(text)` | `90s`, `30m`, `2h` or seconds, as imux reads durations everywhere |
| `State` | `Working`, `Waiting`, `NeedsPerson`, `Done`, `Failed`; `name()` gives the word events use |
| `Exit` | how a program ended: its exit code, when known |
| `Look` | what a look found: `state`, `answer` to give, `because` |
| `look(settings, profile, screen, quiet, exit)` | the state a screen shows |
| `needs_person(settings, screen)` | the escalate phrase on a screen, if any |
| `QUIET` | 1.5 s: how long a prompt must be quiet to count |
| `cli::main(args)` | `imux agents ARGS` |

```rust
use std::time::Duration;
use imux_agents::{Settings, State, built_in, look};

let settings = Settings::default();
let claude = built_in("claude").unwrap();
let screen = "Edit main.rs\nDo you want to make this edit?\n❯ 1. Yes";
let seen = look(&settings, &claude, screen, Duration::from_secs(3), None);
assert_eq!(seen.state, State::Waiting);
```

`token_budget` and `total_token_budget` hold Claude Code's agents; for a
CLI whose tokens imux does not read, use its own limits
([Agents](../agents.md)).
