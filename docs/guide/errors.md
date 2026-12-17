# Errors and watches: the tree weighed by signals

A command that fails in a pane weighs on the tree until you clear it, so
you can see it from any workspace and follow it down to the pane.

![A test pane whose last command failed: its title and the workspace's chip carry the error](../img/errors.svg)

- **What counts.** A command the pane's shell ran that exited non-zero,
  and the program a pane was opened on (`exec`, `popup`, a task of
  imux dag) exiting non-zero. A terminal joins stdin, stdout and stderr
  on one pseudo-terminal and a command's exit status goes to its parent
  (the shell), never through the terminal, so imux asks the shell to say
  it: zsh, bash and fish opened in a pane get a prompt hook that writes
  OSC 133;D;<status> after each command (nothing for an empty line),
  OSC 133;C as one starts and OSC 7 with the folder at each prompt, as
  kitty, WezTerm and VS Code do. It goes in through the environment
  alone (zsh's `ZDOTDIR`, bash's `PROMPT_COMMAND`, fish's
  `XDG_DATA_DIRS`), each put back as the shell starts; your files are
  read as ever and never written. Each mark the hook writes is signed
  with a secret of the pane's own, which the shell reads from a file and
  removes as it starts (never in its environment): in a hooked pane an
  unsigned mark (`cat` of a file holding one, a remote shell's) is a
  program's output, never the shell's word. bash's hook puts itself back first in
  `PROMPT_COMMAND` at each prompt (what your files put before it is
  kept, after it), so it reads the command's status, not another's. A
  bash started from the hooked one (`exec bash`) has no secret to sign
  with: it says once that its prompt is its own, and the pane stops
  waiting on the old shell (not where `PROMPT_COMMAND` is an array, as
  `PROMPT_COMMAND+=(…)` makes one: bash never hands an array on). zsh's mark for a line left unended
  (`PROMPT_SP`, `PROMPT_EOL_MARK`) is drawn by the hook after it says the
  command ended, so it is never taken for output; where your files turn
  `prompt_sp` off, none is drawn. zsh's and bash's prompt starts with
  the mark of a prompt (OSC 133;A, put first in `PS1` at each prompt, a
  theme's too; never in a `PS1` you export, where a program could read
  the secret): a prompt drawn again under something the shell wrote at
  it (zsh's `[1] + done sleep 1`, a list of completions) says where it
  begins now, and an iterm shows what was written above its box. `service shell-integration off` in the
  config leaves shells as they are. In a pane imux did not hook (that
  setting, or a shell it does not know), a prompt that writes OSC 133;D
  itself (yours, or another tool's) is read the same way, though the
  commands it names are not kept in the input history.
- **The weights.** A pane weighs its failures since it was last
  cleared; a container the sum of the panes under it; a workspace the
  sum of its panes, floating ones too.
- **How they show.** The workspace's number on the bar in the weight's
  colour with its count (`2✗3`), from the warning's colour at one
  toward the danger's at four and more; the pane's title with its count
  (`✗2`); and the lines of the pane and of every container above it
  (all but the workspace's root, which the bar's number is) in their
  weights' colours, the heavier outer ones over the inner, so the lines
  join from the workspace's edge down to the pane that failed.
- **Going there, clearing.** `$mod+Space e n` goes to the next pane with errors
  or a warning or error told about it not yet seen (switching
  workspace; one weighed in colour is one gone to), `$mod+Space e p` to the one
  before; `$mod+Space e c` clears the
  focused pane's (`:errors next`, `:errors previous`, `:errors clear`).
- **Watching for a line.** `:/ ERROR` watches every pane's output from
  now on (a regular expression, smart case, as `/` searches; `;` and
  all): a line that matches in a pane weighs on the tree as a failure
  does, in the info colour, `◆` and its count on the workspace's number
  (`3◆2`) and the pane's title, its lines and its containers' coloured
  where no failure is. Looking at the pane (focusing it) sees its
  matches; `$mod+Space e m` and `$mod+Space e M` go to the next and previous pane
  with unseen ones; `$mod+Space e c` clears them with the errors. One watch at a time, a
  new one replacing it; `:/` alone (`:watch off`) stops it
  (`:watch PATTERN` is the same as `:/ PATTERN`).
- **For programs and agents.** `pane.failed` is published as a failure
  is seen (`{pane, code, from: "shell" | "exit", errors, workspace}`),
  and a pane's events stream gets `{"event": "failed", ...}`;
  `pane.errors` lists the panes with errors, unseen notices or unseen matches,
  `pane.clear_errors` clears one or all (`imux call pane.errors`).

**Next:** [Notices, progress and running commands](notices.md), or back to [the guide](../usage.md).
