# Advanced

Working at the speed of thought: modes of your own, timers and chained
commands, imux learning how you work and putting what you use most
within reach, and the whole key design behind it.

| page | you learn |
|---|---|
| [Modes](modes.md) | modes of your own, timers, commands chained |
| [Ranking](ranking.md) | what you use most, first; the operator |
| [Keys](../keys.md) | every key, in its three layers |
| [Key design](../key-design.md) | why the keys are as they are |

## The keys at this level

- **Modes.** `keys i3` in the config gives i3's keys: COMMAND first,
  where single letters arrange (`h j k l`, `b` `s`, `f`), `i` to type
  and `$mod+Esc` back, with VISUAL for the tree and RESIZE. The simple
  keys you started with have modes too, entered from the menu (`m`).
- **A prefix.** `set $mod Ctrl+b` makes `$mod` a key pressed first, as
  tmux's prefix, for terminals or desktops that keep Alt.
- **A program's own keys.** `passthrough nvim` gives the `$mod` keys to
  nvim while it runs (never `$mod+Space`); `$mod+Shift+Esc` sends the
  next key to the program as typed, once.
- **Your own.** `bindsym`, modes of your own with `--once` and
  `--timeout`, groups of your own in the menu (`leader`), `keys tmux`
  for tmux's letters.

When you want imux to do the work, go on to
[Orchestration](../orchestration.md) and [Extensions](../extensions.md).

```{toctree}
:hidden:

Modes <modes>
Ranking <ranking>
```
