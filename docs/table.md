# The table pane

A table pane shows a table that a source fills: a script, a plugin, a
service, any program. The source writes JSON lines to the pane's `feed`
stream. What the person does in the pane comes back as JSON lines on its
`events` stream: a row picked, an action run with its form's values, a
key the table does not take.

The table is i3tui's `StreamTable`, so any program built on i3tui can
use the same table and the same lines. The pane adds the streams and
keeps its view (the order of its columns, the hidden ones, the sort)
with the session.

```console
$ imux call pane.open '{"kind": "table", "name": "prices"}'
{"pane":7}
$ ./prices.py | imux stream --send -p 7 feed &
$ imux stream -p 7 events | ./on-events.py
```

A table opens through `pane.open` (or a script's `pane open`), never
empty from the picker: without a source it has nothing to show.

`examples/market/market.py` is a fuller source: a made-up market as six
tables (equities, crypto, FX, an order book, a trade blotter, positions)
from one price model. A buy in one table fills in the blotter and moves
the positions, and picking a quote turns the order book to it. It also
fills a [candlestick chart and a depth ladder](charts.md) for the order
book's instrument. `make demo` shows it on its tenth workspace.

![Quotes, an order book and positions: a table pane each, filled by market.py](img/tables.svg)

How to use them is in [tables and charts](guide/tables-and-charts.md).

## What the source writes

Each line is one JSON object. The first is the **schema**; no row is
taken before it. A later schema replaces the columns and actions and
keeps the rows. (The schema below is spread over lines to read; a
source writes it on one, as the examples further down are.)

```json
{"schema": {
  "title": "Prices",
  "columns": [
    {"key": "ticker", "name": "Ticker"},
    {"key": "price", "name": "Price", "type": "number"},
    {"key": "open", "name": "Open", "type": "bool"}
  ],
  "actions": [
    {"key": "w", "name": "Chart", "intent": "fdc3.ViewChart"},
    {"key": "b", "name": "Buy", "intent": "fdc3.Trade", "fields": [
      {"name": "qty", "label": "Qty", "type": "number", "min": 1, "max": 9,
       "required": true, "message": "Qty must be from 1 to 9"},
      {"name": "side", "type": "choice", "options": ["Buy", "Sell"], "default": "Buy"},
      {"name": "note", "type": "text"}
    ]}
  ]
}}
```

* A column's `type` is `string` (the default), `number` (right-aligned,
  sorted as numbers, with its min, max and mean in the menu; `###` when
  a cell is too narrow for its number, never its first digits) or
  `bool`. Empty cells sort last, up or down.
* An action's `key` is one letter or digit, but not `j` or `k`. Without
  `fields` it runs at once; with them it opens a form first. A field's
  type is `string`, `text` (lines), `number` (`min`, `max`), `choice`
  (`options`, one shown at a time), `radio` (`options`, all shown in a
  row), `checks` (`options` as checkboxes, any checked: a list is sent),
  `bool` (a toggle), `password` (typed hidden, Ctrl+r shows it; `least`
  characters), `slider` (`min`, `max`, `step`) or `date` (`2026-12-13`,
  `min` and `max` days if given; the arrows go a day or a week,
  PageUp and PageDown a month, and Enter picks the day). `required` (of a `string`, `number` or
  `password`), `message` (what a refused `number` or `password` says),
  `default` (for `checks` a list) and `from` are optional. `from` names a column: the field
  starts with the row's cell in it, so an edit form shows what is there.
* An action's `intent` is the FDC3 intent it raises with the row's
  context ([FDC3](fdc3.md)).
* `"menu": false` leaves the table's menu out: no `≡`, and `m` does
  nothing. `"actions": false` leaves its actions out: no `A`, and `a`
  does nothing. `"status": false` leaves its status bar out, focused or
  not, and its rows take that line. A program embedding i3tui's
  `StreamTable` says the same with `.menu(false)`, `.actions(false)`
  and `.bar(false)`. Nushell's tables have
  no menu and no actions for now, and never a status bar.
* A column's `trend`, `sign` and `tone`, and the schema's `colours`,
  choose how it is coloured ([the colour code](#the-colour-code)).

After the schema, each line says one or more of these:

| key       | what it does |
|-----------|--------------|
| `title`   | the pane's title |
| `status`  | what the source is doing, shown on the table's bar |
| `rows`    | every row, in place of those there |
| `upsert`  | rows by key: changed, or added |
| `remove`  | keys of rows to take away |
| `alert`   | text, or `{"level": "info"\|"warn"\|"error", "text", "row"}` |
| `alerts`  | a list of alerts |
| `clear`   | `"rows"` or `"alerts"` |

A row is `{"key", "context", "highlight", …its cells by column key}`,
or `{"key", "cells": {…}, "context", "highlight"}`. Its `key` names it for `upsert` and
`remove`. Its `context` is its FDC3 context (`{"type":
"fdc3.instrument", "id": {"ticker": "AAPL"}}`), sent back with what is
done to it. Its `highlight` is a tone that colours the whole row (see
[the colour code](#the-colour-code)). In an `upsert`, a highlight that
is left out stays as it was, and `null` takes it away.

```json
{"rows": [{"key": "a", "ticker": "AAPL", "price": 190.5, "context": {"type": "fdc3.instrument", "id": {"ticker": "AAPL"}}}]}
{"upsert": [{"key": "a", "price": 191.2}], "status": "live"}
{"alert": {"level": "warn", "text": "AAPL halted", "row": "a"}}
```

A line that does not read is skipped, and the lines after it are still
taken. The menu's Sources tab says how many lines came and why the last
one was refused, and so does `pane.list` (`status.last_error`).

The Sources tab also lists the inputs: each program connected to the
pane's `feed` stream. A row shows its process, the script it runs
(found from the writer up through its parents to the first that is not
imux), and `●` when it runs in one of the session's panes. Enter on one
focuses that input's pane, showing its workspace. `e` opens its script in your editor (the
config's `editor`, `$VISUAL`, `$EDITOR`, else nvim) in a pane of its
own. The script and pane are read from `/proc`, so they are found on
Linux only; elsewhere the list shows the process alone.

## The colour code

Every table uses one colour code, taken from trading screens. A price
that rose, a bid, or an alert looks the same in every pane. Text is
drawn on the terminal's own background, so the table is see-through.
Only a flash, a highlighted row and the cursor's row get a background.

| tone | means | text | row background | names a source may use |
|------|-------|------|----------------|------------------------|
| up | gained, ticked up | `#00C853` green | `#0C2B1A` | `up`, `gain`, `positive` |
| down | lost, ticked down | `#FF4545` red | `#331012` | `down`, `loss`, `negative` |
| buy | the buy side: a bid, a long, a buy fill | `#4ADE80` light green | `#0C2B1A` | `buy`, `bid`, `long` |
| sell | the sell side: an ask (offer), a short, a sell fill | `#F87171` light red | `#331012` | `sell`, `ask`, `offer`, `short` |
| warn | near a limit: a big move, a partial fill | `#FFB020` amber | `#3A2A00` | `warn`, `warning` |
| alert | needs action now: an alert hit, a reject | `#FFFFFF` bold | `#B71C1C` | `alert`, `danger`, `error`, `reject` |
| info | yours or working: your order, the inside market | `#4FC3F7` blue | `#0D2638` | `info`, `own`, `working` |
| muted | done or stale: filled, cancelled, halted | `#808080` grey | none | `muted`, `dim`, `filled`, `cancelled`, `stale`, `halted` |

What a schema and its rows can ask for:

* **`"trend": true`** on a number column marks a price that ticks.
  Each time a cell's number changes, ▲ or ▼ follows it in the up or
  down colour. The cell also **flashes** for 0.8 s: white on `#006B2D`
  going up, white on `#8B1A1A` going down. The arrow and colour stay
  until the next change. The same number sent again is not a tick.
* **`"sign": true`** on a number column colours it by sign: above zero
  in the up colour, below zero in the down colour, zero plain. Use it
  for a net change, P&L or a signed position.
* **`"tone": NAME`** on a column draws all its cells in that tone, such
  as a book's bid side in `bid` and its ask side in `ask`.
* **`"highlight": NAME`** on a row gives the whole row that tone's
  background and text colour, to the pane's edge. A column's tone,
  sign and ticks still colour the text on it, except on an `alert`
  row, which stays white on red.
* **`"colours": "red-up"`** in the schema swaps up and down (and buy
  and sell backgrounds), as markets in China, Japan and Korea draw
  them. The default is `"green-up"`.

On the cursor's row, its background replaces the row's, but the
coloured text stays. A flashing cell stays flashing there.

A quote board, an order book and a blotter:

```json
{"schema": {"title": "Equities", "columns": [{"key": "symbol", "name": "Symbol"}, {"key": "bid", "name": "Bid", "type": "number", "trend": true, "tone": "bid"}, {"key": "ask", "name": "Ask", "type": "number", "trend": true, "tone": "ask"}, {"key": "last", "name": "Last", "type": "number", "trend": true}, {"key": "change", "name": "Chg %", "type": "number", "sign": true}]}}
{"rows": [{"key": "AAPL", "symbol": "AAPL", "bid": 190.48, "ask": 190.52, "last": 190.5, "change": 1.2}, {"key": "TSLA", "symbol": "TSLA", "bid": 171.1, "ask": 171.2, "last": 171.15, "change": -4.1, "highlight": "warn"}]}
{"upsert": [{"key": "AAPL", "last": 190.61, "bid": 190.59, "ask": 190.63}]}
```

The last line makes AAPL's Last, Bid and Ask show ▲ and flash green.
TSLA's row stays amber, because it moved more than a desk's limit.

```json
{"schema": {"title": "Order book", "columns": [{"key": "bids", "name": "Bid size", "type": "number", "tone": "bid"}, {"key": "bid", "name": "Bid", "type": "number", "tone": "bid"}, {"key": "ask", "name": "Ask", "type": "number", "tone": "ask"}, {"key": "asks", "name": "Ask size", "type": "number", "tone": "ask"}]}}
{"rows": [{"key": "1", "bids": 300, "bid": 190.48, "ask": 190.52, "asks": 500, "highlight": "info"}, {"key": "2", "bids": 800, "bid": 190.47, "ask": 190.53, "asks": 1200}]}
```

```json
{"upsert": [{"key": "17", "side": "Buy", "symbol": "AAPL", "qty": 100, "price": 190.52, "highlight": "buy"}, {"key": "18", "side": "Sell", "symbol": "MSFT", "qty": 50, "price": 410.1, "highlight": "sell"}, {"key": "19", "side": "Buy", "symbol": "NVDA", "qty": 10, "price": 120.3, "highlight": "info"}]}
```

`examples/market/market.py` uses every part of the code:

* its quote tables tick their bids, asks and last prices, and colour
  the day's change by sign;
* a quote's row turns `warn` after a 3% move, `info` while a price
  alert watches it, and `alert` for five seconds once the alert is hit;
* the book's sides are `bid` and `ask`, and its inside market is
  `info`;
* the blotter shows `buy` and `sell` fills, with your own fills in
  `info`;
* positions show quantity, P&L and P&L % by sign, and a position down
  more than 5% turns `warn`.

The colours are i3tui's tones, so any program built on i3tui draws the
same code.

## What comes back

The pane's `events` stream:

| event | when | with |
|-------|------|------|
| `{"event": "pick"}` | Enter on a row | `row` (its key), `cells`, `context` |
| `{"event": "action"}` | an action run on a row | `action` (its key), `name`, `intent`, `values` (its form's, by field name), `row`, `cells`, `context` |
| `{"event": "key"}` | a key the table does not take | `key` |
| `{"event": "sort"}` | the sort changed | `path` (the column), `state`: `asc`, `desc`, or none |
| `{"event": "columns"}` | a column moved, hidden or shown | `values.order`, `values.hidden` |
| `{"event": "resize"}` | its size changes | `cols`, `rows` |
| `{"event": "fdc3"}` | a context on its channel, an intent raised to it, how a row's intent went | `kind`: `context`, `intent`, `raised`, `unraised` ([FDC3](fdc3.md)) |

A row picked with a `context` broadcasts it on the pane's channel, and
a context told on the channel moves the cursor to the row with the same
context ([FDC3 in panes](fdc3-panes.md#tables)).

## How it looks

The headings sit across the table's top, and the rows under them. The
bar along the bottom shows the title, the status, where the cursor is
and the sort. The table draws no frame of its own: the pane's is
enough.

## Keys

In INPUT (a click on the pane puts it there):

| keys | do |
|------|----|
| `h j k l`, the arrows | move; `k` from the first row goes up to the headings |
| `g g`, `G`, Ctrl+d, Ctrl+u | the first row, the last, half a page down, up |
| `s` | sort by the cursor's column |
| `a` | the row's actions; an action's key runs it |
| Enter | pick the row (on the headings: sort) |
| `/`, `n`, `N` | search the rows, the next match, the one before |
| `m` | the menu: Columns, Sort, Alerts, Sources |

The cursor starts on the first row. The keys are i3tui's, remapped in
the config as any `StreamTable`'s are. In a form, Tab moves between
fields and Ctrl+s sends it.

The mouse works too: click a row to move to it, click a heading to
sort by it, drag a heading onto another to move its column there, and
turn the wheel to scroll.

The pane's commands, for `:` or `pane.run`: `sort COLUMN` (down, up,
then off), `hide COLUMN`, `menu`, `alerts`, and `key KEYS` (presses
keys in the table, as if typed: `key a w`).

## Limits

A table keeps at most 100,000 rows, 256 columns, 36 actions, the
newest 200 alerts, and 1,024 characters of a cell. A line is at most
4 MiB. Only the rows in sight are drawn. A sort is made again only when
the rows or the sort change.
