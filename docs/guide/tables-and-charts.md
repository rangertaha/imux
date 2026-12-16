# Tables and charts

A pane can be more than a terminal. A table, a candlestick chart and a
depth ladder are panes a program fills: it writes JSON lines to the
pane's `feed` stream and reads what you do on its `events` stream. This
page is how they work in use; [the table pane](../table.md) and
[the candles and ladder panes](../charts.md) say what a source writes.

## A market to try them on

`examples/market/market.py` makes up a market (prices are a random walk
each, nothing fetched) and fills tables from it:

```sh
examples/market/market.py quotes book positions &   # three tables
examples/market/market.py chart ladder &            # the book's instrument
examples/market/market.py &                         # all eight
```

Each name opens a pane of its own beside the focused one. Where there
is no room (a terminal and a table want 40 columns each), it opens as
a tab there instead. `make demo` shows them all on its tenth workspace.

![Quotes, an order book and positions: a table pane each](../img/tables.svg)

## Moving around a table

A click on a table, or `i`, puts it in INPUT; then:

- `h j k l` or the arrows move, `g` and `G` go to the first and last
  row, Ctrl+d and Ctrl+u half a page.
- `k` from the first row goes up to the headings, where `s` sorts by
  that column: up, down, off.
- Enter picks a row. In the market, picking a quote turns the order
  book, the chart and the ladder to it.
- `a` on a row shows its actions, and an action's key runs it: on a
  quote, `b` buys and `s` sells, each asking quantity and price in a
  form (Tab between fields, Ctrl+s sends). The trade shows up in the
  blotter, and the positions move.
- `m` opens the menu: the columns to show, hide and move, and the
  alerts a source raised.

A table keeps its column order, the columns hidden and its sort with
the session. Prices flash green or red as they tick up or down, and a
table not focused gives its bottom row to its rows, so a desk of tables
side by side shows data, not bars. The colours follow one code across
every table ([the colour code](../table.md#the-colour-code)).

## Candles and the ladder

![The order book's instrument as candles, and its depth as a ladder](../img/charts.svg)

The chart's top line reads out the candle under the crosshair: `h` and
`l` move it, `G` goes back to the newest, `+` and `-` set how close the
candles sit. The ladder lists prices down the middle, bids left and
asks right, each size on a bar as long as its share of the largest.
Its `b` and `s` ask the source for a buy or a sell at the price under
the cursor. The market works it as an order, drawn in blue in the outer
columns, until the price reaches it and it fills.

## Linked by channels

The market's tables share what is picked over [FDC3](../fdc3.md)
channels: panes on the same channel hear each other's contexts, so the
book follows the quote picked. `:open channels` shows every channel and
the panes on it; any program can join one.

![The channels pane between two tables on the Red channel](../img/channels.svg)

## Your own

Any program that writes JSON lines can fill one:

```console
$ imux call pane.open '{"kind": "table", "name": "jobs"}'
{"pane":7}
$ ./jobs.py | imux stream --send -p 7 feed &
$ imux stream -p 7 events | ./on-events.py
```

A Rune script opens one with `pane open`, and `pane.read` gives a
table's rows back as text. What the source writes is in
[the table pane](../table.md#what-the-source-writes).
