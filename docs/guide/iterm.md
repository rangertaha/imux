# The iterm: a box below, the output above

An iterm is a terminal pane typed into the way an AI tool's chat is:
what you type goes in an input box at the pane's foot, and what the
shell writes shows above it, one block a command. It is a shell like
any other pane's (the same program, its history, its scrollback), only
shown another way.

![An iterm: three commands typed in its box, each one's output a block with its folder, status and time](../img/iterm.svg)

```console
❯ cargo test                                  ~/src/imux  ✓ 4.2s
running 412 tests
test result: ok. 412 passed
❯ git status                                  ~/src/imux  ✓ 31ms
On branch main
─ ~/src/imux  ⎇ main  ✓ 31ms ─────────────────────────────────────
❯ █
```

Open one with `open iterm` (`$mod+Space t i`), or make every new shell pane
one with `default_pane iterm` in the config (or `:set default_pane
iterm`): `open`, `$mod+Return`, a new workspace's and a new view's first
pane, and the session's first. `open terminal` (`$mod+Space t t`) opens a
terminal whichever is the default; `exec` and `popup` always do.
`$mod+Shift+i` (`:pane iterm`, `on` or `off`) shows the focused pane one
way or the other, its shell and what it wrote kept. A saved layout keeps
each pane's way (`"kind": "iterm"`), and `pane.open` takes
`"kind": "iterm"`.

**The box.** It is a line editor of imux's own, its keys readline's
(`Ctrl+a`, `Ctrl+e`, `Ctrl+w`, `Alt+b` …). Enter runs the line, unless it
is not finished: a `\` at its end, or a quote or bracket left open, and
Enter adds a line, as a shell would ask for one. `Shift+Enter` (where
the terminal tells it) or `Ctrl+j` always adds one. The box grows with
its text to ten rows, or a third of the pane, then scrolls inside. A
paste goes in the box and never runs by itself: Enter runs it.

- `Up` and `Down` move between the box's lines, then through the
  commands run before: this pane's first, then the session's, then every
  session's the store keeps (with `imux store` running and the input
  history on; read when `Up` first needs them, again a minute later). What
  is typed picks only the commands beginning with it, as fish's do.
  `Ctrl+r` opens the input-history finder; what you pick goes in the box.
- `Tab` completes the word under the cursor: a command's name from
  `PATH`, else a path (a folder's with its `/`); with several, what they
  share, then `Tab` and `Shift+Tab` step through them, shown above the
  box. With none of its own, the commands run before that begin with the
  line (the same ones `Up` reaches, the newest first); with none of those
  either, the box hands the line to the shell's own completion (git's
  branches, your shell's completions) and takes back what it made.
- `:` on an empty box opens imux's command line on the box's row, its
  completions and history the same as `:` everywhere (`:split v`,
  `:set default_pane iterm`). `::` puts a `:` in the box for the shell,
  as `: ` does.
- `Ctrl+c` drops what is typed (on an empty box it goes to the shell);
  `Ctrl+d` on an empty box ends the shell; `Ctrl+l` clears the output;
  `Page Up` and `Page Down`, and the wheel, read the output back.

**The border** above the box says where the shell is (its folder, the
git branch) and how the last command went (`✓ 4.2s`, `✗ 2`), and what
keys do while something is going on.

**Blocks.** Each command's output comes under a header in place of the
prompt and line the shell drew: the command, then where it ran, how it
ended and how long it took (`✓`, `✗ 2`, `… running 3s`). Click a header
to fold its block. `Ctrl+Up` in the box (or `$mod+Space b`) walks the
blocks from the last: `j` and `k` (`]` and `[`) move, `Enter` folds,
`y` copies the block's output, `Y` its command, `r` runs it again, `o`
opens its output in a pager pane, `Esc` goes back to the box. Every
key of the box and the blocks is in [keys](../keys.md#the-iterm).

**Copying.** Drag over the output, headers and all, to choose it as the
iterm shows it: it is highlighted, and copied as you let go (`copied 3
lines` on the border). Dragging past the top or the foot reads the
output back as it goes; `Shift+click` moves the end of what is chosen and
copies it;
a key, or a click, drops it (`Esc` only that). A program that takes the
mouse has it, as in a terminal. VISUAL's scrollback (`$mod+Space y`) reads
the terminal as it is, prompts and all.

Blocks need the marks a hooked shell writes (zsh, bash and fish are
hooked as they start: `service shell-integration`). A shell that writes
none (`sh`, one over ssh) shows its output as it is, and the border says
`no command marks: blocks off`. Each line the box sends it is shown
`❯ ` and the line, in place of the shell's prompt and its echo, and the
prompt it waits at is left out; a line typed to a program reading (no
prompt before it) is shown as it is. Everything else works the same.

**While a command runs**, the box is what you type to it a line at a
time: `↳` before the line, the border naming the program, Enter sending
the line (a `read`, a REPL, a password prompt, which the box hides as
you type while the terminal does not echo). `Ctrl+c`, `Ctrl+d`, `Ctrl+z`
and `Ctrl+\` go to it as a terminal sends them. A program that takes
the whole screen (an editor, a pager: the alternate screen) or reads
keys one at a time (ssh, fzf) has the whole pane, as in a terminal, and
the box comes back when it is done.

**The shell's own editor.** `iterm_editor shell` in the config makes
the box of every iterm opened from then on your shell's line editor
instead of imux's (`pane iterm editor shell`, or `imux`, switches one
pane; `pane iterm editor` the other way). Every key goes to the shell
as in a terminal, so its own bindings, its completion and its `Ctrl+r`
are yours, and the box shows its line as it edits it: the rows from
where its prompt began to its cursor, its prompt and all. While a
command runs the box shows the line the program reads on. The output
above is the same blocks; `Ctrl+Up`, `Page Up` and `Page Down`, the
wheel and a drag are the iterm's still. `:` is the shell's here: imux's
command line is `$mod+Space :`, as from any terminal.

**Next:** [Errors and watches: the tree weighed by signals](errors.md), or back to [the guide](../usage.md).
