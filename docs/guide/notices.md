# Notices, progress and running commands

A notice tells you something without your having to look: it is
counted on the bar for every client attached, and told to the desktop
when no one is looking.

- **Who posts one.** `:notify [info|warn|error] TEXT`; `imux notify
  [--level warn] [--title T] TEXT` from any shell (from inside a pane,
  the notice is about that pane; `-p N` names another); a script's
  `imux::notice("warn", "disk 90%")`; an extension's `notice.send`; a
  program's own escape, OSC 9 (`printf '\e]9;build done\a'`, as iTerm2
  reads it) or OSC 777 (`\e]777;notify;TITLE;BODY\a`, as urxvt and
  foot do); and a command of ten seconds or more ending in a hooked
  shell ("done after 42s", or an error "failed (2) after 3m 05s").
- **How it shows.** `⚑3` at the bar's right, before the extensions' segments and the clock: the
  notices not yet seen, in the colour of the most urgent. A click there
  (or `:notices`) lists them, the newest first; Enter goes to one's
  pane. A warning or an error about a pane weighs it on the tree as a
  failure does (a warning one, an error four) until it is seen: that
  pane focused, `$mod+Space e c` there, or `:notices clear`. A notice about the
  focused pane is seen as it comes. The last 200 are kept, each cut to
  4 KB of text and a 256-character title. A program printing notices
  faster than the session takes them (a loop of OSC 9s) has at most 16
  waiting at a time; the rest are counted and told as one notice,
  "(and N more notices from this pane, not kept)", at the most urgent
  level of those left out. A warning or an error past the 16 takes the
  place of an info one waiting, so its text is kept. The session's own
  notices ("failed (2) after 3m 05s") are never left out.
- **The desktop.** When no client is attached, or no attached
  terminal has the focus (imux asks the terminal to report it), each
  notice goes to the desktop too: `notify-send` (warnings and errors
  as critical), or `osascript` on macOS; at most one each three
  seconds, the next saying how many more there were.
  `desktop-notices off` in the config keeps them on the bar.
- **Progress.** A program that says how far it has got (OSC 9;4, as
  Windows Terminal and ConEmu read it: `\e]9;4;1;42\a` is 42%, `;2` an
  error, `;3` busy, `;4` paused, `;0` done) fills the line just above
  its pane as far as it has got, a solid bar: green going, red stopped by
  an error, amber paused, the whole width blue busy. Below the screen's
  top that is the pane's top line (its name over it as it is); at the top,
  the bar's row over the pane's columns, underlined. It shows on the title too (`42%`) and on its workspace's
  number on the bar (`2·42%`, the least advanced pane's, an error's
  first). A script says it with `imux progress 42` (`busy`, `error 80`,
  `paused 50`, `done`), which writes the escape to the terminal it runs
  in, its own output left alone. `:monitor` shows the **monitor** at the
  tiling's top right: a row for each pane in progress in any workspace
  (its workspace and name a chip, its description filled as far as it
  has got, the percent at its end); a click on a row brings its pane
  into view, and `:monitor` again hides it:

  ```sh
  for i in $(seq 0 10 100); do imux progress "$i"; sleep 1; done
  imux progress done
  ```

  ![The monitor: every pane in progress, in any workspace](../img/monitor.svg)
- **Running time.** A hooked shell says when each command starts (OSC
  133;C) as well as how it ended: while the focused pane's runs past
  two seconds, its time shows on the bar just before the clock, with no
  mark (`1m05s 12:14`).
- **The folder.** A hooked shell says its folder at each prompt (OSC
  7), which imux takes over the process's own when it is a folder here
  too: new panes open there, and a shell that `cd`s is followed at once.
- **For programs and agents.** `notice.posted` is published as each is
  posted; `notice.list` gives those kept (`imux call notice.list`).

**Next:** [Input history: what you typed and pasted](input-history.md), or back to [the guide](../usage.md).
