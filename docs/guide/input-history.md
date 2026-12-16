# Input history: what you typed and pasted

Everything you type or paste into a terminal is kept, so you can find
it again, paste it again, and see how you type. On by default;
`input-history off` in the config keeps nothing.

![The input-history finder: two lines typed earlier found by cargo, the one picked previewed](../img/history.svg)

- **What is kept.** The lines you enter (what you typed up to Enter,
  your backspaces and Ctrl+U applied), your pastes whole (their line
  ends kept as `\n`, however your terminal sent them; what you type
  after a paste of several lines is a line of its own), the commands
  your shell ran in its own words (OSC 133;C's `cmdline_url`, as kitty
  reads it: a line recalled with Up and edited is kept as it ran) with
  how each ended and how long it took, and the snippets you keep. A
  line typed just before its shell says the command is that command,
  kept once. Only your own keys and pastes count: what a script, an
  extension or an agent types into a pane (`send`, `pane.type`) does
  not.
- **Passwords too.** What you type at a prompt that hides it (sudo,
  ssh) is typed like anything else and kept like anything else. The
  store's database is yours alone (`0700`); `input-history off` if that
  is not what you want.
- **The finder.** `:input` (or Space f i) finds it as Telescope finds files: the
  entries in a list, the newest first, the prompt under it with the
  count (`12 / 340`), the one on shown whole beside it (all the lines of
  a paste or snippet) with when, in which pane and how it ended. A fuzzy
  search, as the finder's; Tab goes between All, Commands, Lines, Pastes
  and Snippets. Enter pastes it into the focused terminal and goes to
  INPUT: it is not run until you press Enter there. Several lines go in
  whole only where the program asked for bracketed paste (bash, zsh,
  fish and most editors do); elsewhere (`sh`, a plain `read`) a line's
  end would be Enter, so only the first line is put back and the bar
  says how many were not.
- **Snippets.** In a terminal's scrollback (Enter from VISUAL), select
  with `v` or `V` and press `s`: the selection, several lines and all,
  is kept as a snippet (and copied), for `:input` to paste again.
- **From the shell.** `imux history [-k command] [WORDS]` prints the
  newest entries holding every word, each text once, the newest last
  as a shell's `history` does, control characters written as escapes
  (`\u{1b}`), never sent to your terminal (`--json` for times, panes and exit
  codes); `imux call input.history '{"text":"docker","kind":"paste"}'`;
  an agent's `input_history` tool. `input.replay` pastes an entry into
  a pane again (as a paste: not run until Enter).
- **Kept for longer.** The session keeps the last 5000 entries.
  `imux store` keeps it for 30 days (`--input-days`), searched across
  sessions with `store.typed`. One store holds the database at a time:
  with several sessions, the first to start one keeps; the others' wait
  for it, keeping nothing until then (their `.log` says so).
- **How you type.** `:stats` shows your words a minute (pauses of two
  seconds or more left out), keys, backspaces and pauses, and the
  lines, commands (failed ones too), pastes and snippets you entered;
  `input.read` gives them as figures, with the share of keys that were
  backspaces.

**Next:** [Notes and chat](notes-and-chat.md), or back to [the guide](../usage.md).
