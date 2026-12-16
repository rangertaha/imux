# Pane kinds

Most panes hold a terminal. Some hold something else, made for one kind
of work, and each is opened by name (`:open NAME`, or
`pane.open {"kind": "NAME"}`):

![Six kinds of pane](diagrams/pane-kinds.svg)

| kind | what it is | page |
|---|---|---|
| `terminal` | a shell or any program, the default | [Panes](guide/panes.md) |
| `iterm` | a terminal typed into from a box below its output, each command a block | [The iterm](guide/iterm.md) |
| `nu` | nushell lines, each result a table | [Nushell](nushell.md) |
| `table` | a table a program fills with JSON lines | [Table feed](table.md) |
| `candles`, `ladder` | a candlestick chart, a depth ladder, filled the same way | [Chart feeds](charts.md) |
| `channels` | the context links: channels and intents | [In panes](fdc3-panes.md) |

[Tables and charts](guide/tables-and-charts.md) shows the table, chart
and ladder panes at work. A Rune [plugin](plugins.md) can make a kind of
its own, drawn from [widgets](components/index.md).

```{toctree}
:hidden:

The iterm <guide/iterm>
Nushell <nushell>
Tables & charts <guide/tables-and-charts>
Table feed <table>
Chart feeds <charts>
```
