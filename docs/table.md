---
title: The table pane
---

# The table pane

A table pane shows a table that a source fills: a script, a plugin, a
service, any program. The source writes JSON lines to the pane's `feed`
stream. What the person does in the pane comes back as JSON lines on its
`events` stream: a row picked, an action run with its form's values, a
key the table does not take.

The table is ctm-widgets' `table::Table`, so any program built on ctm can
use the same table. The pane adds the streams and keeps its view (the
order of its columns, the hidden ones, the sort) with the session.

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
the positions, and picking a quote turns the order book to it. `make demo`
shows it on its tenth workspace.

## What the source writes

Each line is one JSON object. The first is the **schema**; no row is
taken before it. A later schema replaces the columns and actions and
keeps the rows.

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
  sorted as numbers, with its min, max and mean in the menu) or `bool`.
* An action's `key` is one letter or digit, but not `j` or `k`. Without
  `fields` it runs at once; with them it opens a form first. A field's
  type is `string`, `text` (lines), `number` (`min`, `max`) or `choice`
  (`options`). `required`, `message` (what a refused value says),
  `default` and `from` are optional. `from` names a column: the field
  starts with the row's cell in it, so an edit form shows what is there.
* An action's `intent` is the FDC3 intent it raises with the row's
  context ([FDC3](fdc3.md)).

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

A row is `{"key", "context", …its cells by column key}`, or
`{"key", "cells": {…}, "context"}`. Its `key` names it for `upsert` and
`remove`. Its `context` is its FDC3 context (`{"type":
"fdc3.instrument", "id": {"ticker": "AAPL"}}`), sent back with what is
done to it.

```json
{"rows": [{"key": "a", "ticker": "AAPL", "price": 190.5, "context": {"type": "fdc3.instrument", "id": {"ticker": "AAPL"}}}]}
{"upsert": [{"key": "a", "price": 191.2}], "status": "live"}
{"alert": {"level": "warn", "text": "AAPL halted", "row": "a"}}
```

A line that does not read is skipped, and the lines after it are still
taken. The menu's Input tab says how many lines came and why the last
one was refused, and so does `pane.list` (`status.last_error`).

## What comes back

The pane's `events` stream:

| event | when | with |
|-------|------|------|
| `{"event": "pick"}` | Enter on a row | `row` (its key), `cells`, `context` |
| `{"event": "action"}` | an action run on a row | `action` (its key), `name`, `intent`, `values` (its form's, by field name), `row`, `cells`, `context` |
| `{"event": "key"}` | a key the table does not take | `key` |
| `{"event": "resize"}` | its size changes | `cols`, `rows` |
| `{"event": "fdc3"}` | a context on its channel, an intent raised to it, how a row's intent went | `kind`: `context`, `intent`, `raised`, `unraised` ([FDC3](fdc3.md)) |

A row picked with a `context` broadcasts it on the pane's channel.

## Keys

In INPUT (a click on the pane puts it there):

| keys | do |
|------|----|
| `h j k l`, the arrows | move; `k` from the first row goes up to the headings |
| `g`, `G`, Ctrl+d, Ctrl+u | the first row, the last, half a page down, up |
| `s` (on the headings) | sort by the column: up, down, off |
| `a` (on a row) | its actions; an action's key runs it |
| Enter | pick the row (on the headings: sort) |
| `m` | the menu: Input, Columns, Alerts (Tab, or `1` to `3`) |

In the menu's Columns tab, `j` and `k` move, `h` and `l` move a column
left and right, and Enter hides it or shows it again. In a form, Tab
moves between fields, Enter adds a line in a text field, and Ctrl+s
sends the form.

The mouse works too: click a heading, a row, the `M` (the menu) or a
row's `A` (its actions).

The pane's commands, for `:` or `pane.run`: `sort COLUMN`,
`hide COLUMN`, `menu`, `alerts`, and `key KEYS` (presses keys in the
table, as if typed: `key j a w`).

## Limits

A table keeps at most 100,000 rows, 256 columns, 36 actions, the
newest 200 alerts, and 1,024 characters of a cell. A line is at most
4 MiB. Only the rows in sight are drawn. A sort is made again only when
the rows or the sort change.
