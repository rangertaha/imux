# Agents: imux agents

`imux agents` (`crates/imux-agents`) runs AI agent CLIs in panes, each in
a git worktree of its own, for you to watch and for another agent to
drive (use case U4). As an extension:

```sh
imux agents enable      # with every session from now (imux agents start: this one)
```

![imux: agents, recorded](casts/agents.svg)

With real Claude Code agents, recorded with OBS (`make video
SCENE=agents`): two started from the command line, each in a worktree of
its own; the first asks to make its edit and is answered as another
agent would answer it (`agent.answer`), the second gets to `git push`,
which only a person answers, and is refused; the first's diff read back
(`agent.result`).

<video src="agents.mp4" controls muted playsinline width="100%">
<a href="video/agents.mp4">agents.mp4</a>: Claude Code agents in imux, recorded
</video>

It provides `agent.spawn`, `agent.list`, `agent.read`, `agent.answer`,
`agent.stop`, `agent.result` and `agent.remove`, the MCP tools
`spawn_agent`, `list_agents`, `read_agent`, `answer_agent`, `stop_agent`,
`agent_result` and `remove_agent` (so Claude, through `imux mcp`, starts
and runs its sub-agents in panes you watch), `:agent PROMPT` on the
command line, a notice when one needs you (`claude-3 needs you: …`) and
`agent.*` events. Each agent's screen says its state: working, waiting
for an answer, waiting for a person (only you answer those: an
orchestrator's answer is refused), done or failed. `agent.result` gives
its output (all it wrote, as text, from its first byte: the newest
256 KiB, whatever its pane's size or scrollback) and its worktree's changes (status, stat, diff from where it
began), or an `error` when they cannot be read.

```toml
# ~/.config/imux/agents.toml (all optional)
max_agents = 4          # at once
time_budget = "30m"     # Ctrl+C past it, its pane closed 5 s later: a failure
token_budget = 2000000  # stopped the same way past that many tokens
total_token_budget = 10000000  # all agents together: every one stopped, no more start
worktrees = true        # $XDG_STATE_HOME/imux/worktrees/REPO/AGENT, branch imux/agent/AGENT

[profile.claude]        # built in: claude, codex, aider, gemini
command = ["claude", "--", "{prompt}"]   # after --: never a flag
usage = "claude"        # its tokens read from Claude Code's session files
# a flag's value as --task={prompt}: with no prompt the word goes, as the --
waiting = ["Do you want", "❯ 1."]

[[auto]]                # answered without asking
when = "Trust this folder"
answer = "1"

[[escalate]]            # for a person only (added to git push and rm -rf, always)
when = "kubectl apply"
```

A prompt whose screen holds an `escalate` phrase anywhere waits for a
person, and `agent.answer` weighs the screen again as it answers.

An agent is read as asking once its screen's last lines have stood still
for a second and a half: what it draws again the same, or blinks higher
up, does not count (Claude Code does both as it waits). The words are
matched whole (`Allow` in `Allow command?`, never in `allowed`) whatever
their capitals, an option run onto the next line in a narrow pane is
still the prompt's, and an agent idle at its own prompt, its work done
for now, is waiting too (the claude profile knows its footer, `? for
shortcuts`). A profile's `working` words say it works wherever they are
on its screen (Claude Code's `esc to interrupt`): it is never read as
waiting while they show, however long its last lines stay still.

A prompt is one argument of the agent CLI's command, and the system
takes one of 128 KiB at most: a longer one is refused as it is given
(write it to a file and give a prompt naming it). Started again (`imux
agents stop`, then `start`, or killed), the extension takes on the
agents still in their panes: listed, watched and counted against
`max_agents` as before, with their profile, prompt and worktree, their
output kept from then on. A rename does not start it again: told the
new name (`session.renamed`), it runs on. It knows them by its record, in
imux's encrypted database (with no keychain,
`$XDG_STATE_HOME/imux/agents/ID.json`), `ID` the session's own (as
dag's: kept through a rename and with the saved layout, never another
session's), each agent's pane, title, profile, state and, once it
ended, its exit code, written as agents are spawned, change state, end
and are removed (none while there are none): a pane is taken on only
when it is the pane recorded, of the same number and title. A session
brought back after a crash brings its agents' panes back waiting at
their gates: the extension takes them on and lets those still running
run, their transcripts reading from the first byte; an agent recorded
as ended is never run again: its pane brought back is closed, and it is
listed as it ended (`done`, `failed`, its exit code). A file that does not
read is set aside as `ID.json.unreadable` (`-2`, `-3` and on when one
is there already), and the extension says so (in its log), never
written over. The record goes when the session is ended on purpose or
its saved layout is forgotten (`imux forget NAME`), unless a live
session holds its id or another saved layout (a copy) names it; another session's,
and those set aside, not written for seven days,
are removed as an agents extension starts. A pane only titled `agent
NAME` is never taken for an agent.

Tokens are counted from the files the agent's CLI keeps of its own
session, never from its screen: exact, as the CLI itself counted them.
Claude Code's (`usage = "claude"`, the built-in claude profile's) are
read: imux starts it with `--session-id` (one of its own, or the one in
`args`) and reads `~/.claude/projects/*/ID.jsonl` and its sub-agents'
files (`$CLAUDE_CONFIG_DIR` in place of `~/.claude`), each reply counted
once. `agent.list` gives each agent's `tokens` (`input`, `output`,
`cache_write`, `cache_read`, `total`); a budget counts `total`, cache
reads included. They are read only while a token budget is set, or when
`agent.list` or `agent.result` asks. Not counted, so not held to a token
budget: an agent on another server (`node`), one told to go on with a
session it had (`--resume`, `--continue`), and a CLI whose files imux
does not read (codex, aider, gemini, a command of your own); for those,
the CLI's own limits (`spawn_agent`'s `args`: `["--max-turns", "20"]`).
`total_token_budget` counts every agent's, ended and removed ones too,
for as long as the extension runs.
