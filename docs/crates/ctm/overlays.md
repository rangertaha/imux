# Overlays

What opens over the panes and takes the keys until it closes: the
leader, help, the picker, the map, the menu, the command line, the
settings, the explorer, the timer and choosers. While one is open it is
handed every key; `Escape` closes each.

Each has a page under [UI Components](../../components/index.md):

- [Leader](../../components/leader.md)
- [Help](../../components/help.md)
- [Picker](../../components/picker.md)
- [Map](../../components/map.md)
- [Menu](../../components/menu.md)
- [Command line](../../components/command-line.md)
- [Settings](../../components/settings.md)
- [Explorer](../../components/explorer.md)
- [Timer](../../components/timer.md)
- [Away](../../components/away.md)
- [Choosers](../../components/choosers.md)

## One way to find


Help, the picker, the menu's search, the command line, the map and every
chooser draw in one look, as Telescope draws its finders (results, the
prompt below them, tabs, and a preview beside when there is room), and
match in one way, as fzf's extended search reads a query: each word must
match, in any order.

| a word | matches |
|---|---|
| `word` | its letters in order, anything between (a fuzzy match) |
| `'word` | the word as typed, a run |
| `^word` | text starting with it |
| `word$` | text ending with it |
| `^x$` | the text `x`, whole |
| `!word` | text without it (`!^x`, `!x$` too) |
| `a \| b` | either |

Smart case, a word at a time: one with a capital matches case, one
without ignores it.
