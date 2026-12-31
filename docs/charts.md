# The candles and ladder panes

Two panes that a source fills the way it fills a [table](table.md):
a **candlestick chart** (`candles`) and a **depth ladder** (`ladder`).
The source writes JSON lines to the pane's `feed` stream. What the
person does comes back as JSON lines on its `events` stream. Both use
the tables' [colour code](table.md#the-colour-code): up and down, buy
and sell, info for what is yours.

```console
$ imux call pane.open '{"kind": "candles", "name": "AAPL"}'
{"pane":8}
$ ./bars.py | imux stream --send -p 8 feed &
$ imux stream -p 8 events | ./on-events.py
```

Like a table, they open through `pane.open` (or a script's `pane open`),
never empty from the picker. They are i3tui's `Candles` and `Ladder`,
so any program built on i3tui can draw them too.

`examples/market/market.py chart ladder` fills both for the order
book's instrument; `make demo` shows them in its markets chapter.

![A candlestick chart and a depth ladder for the order book's instrument](img/charts.svg)

## Candles

The candles have wicks as thin lines and bodies hollow when they closed
up, filled when they closed down, in the up (green) or down (red)
colour. A dashed line marks the last price across the chart, its price
boxed on the axis to the left. Volume runs along the bottom in eighths
of a row. In a pane wide enough, a line under it reads out the open,
high, low and close of the candle under the crosshair (else the
newest), coloured up or down.

What the source writes, one JSON object a line, every field optional:

| field | is |
|-------|----|
| `candles` | every candle, oldest first: these replace what was there |
| `candle` | one candle: replaces the newest if it has the same `time`, or an earlier one of the same full date and time; else is added after the newest |
| `last` | the last price, for the dashed line (else the newest close) |
| `title` | the pane's title |
| `decimals` | places a price is said with, 0 to 10 (`null`, the default, from the prices' size) |
| `colours` | `"red-up"` draws gains red and losses green, as markets in China, Japan and Korea do; `"green-up"` is the default |
| `clear` | `true`: forget every candle first |

A candle is `{"time": "09:30", "open": 1, "high": 2, "low": 0.5,
"close": 1.5, "volume": 1200}` (`t o h l c v` for short), or
`["09:30", 1, 2, 0.5, 1.5, 1200]`. Its time is any text (or a number),
shown as it is. Its high and low must hold its open and close, or the
line is refused. Volume is optional. The chart keeps the newest 2,000.
A time of day before the newest candle's is the next day's.
One bar a day needs its date: two of the same time of day are one candle.

```json
{"title": "AAPL 1m", "candles": [["09:30", 190.1, 190.6, 189.9, 190.4, 12000], ["09:31", 190.4, 190.9, 190.2, 190.8, 9000]]}
{"candle": {"time": "09:31", "o": 190.4, "h": 191.0, "l": 190.2, "c": 190.95, "v": 9800}, "last": 190.95}
```

| keys | do |
|------|----|
| `h` `l`, ← → | move the crosshair a candle back or on; onto the newest, it follows the newest again |
| `g`, `G` (Esc) | the first candle, the newest |
| `+` `-` | candles closer together or wider apart |
| Enter | pick the candle under the crosshair |

The wheel moves the crosshair. The `events` stream:

| event | when | with |
|-------|------|------|
| `{"event": "pick"}` | Enter | `time`, `open`, `high`, `low`, `close`, `volume` |
| `{"event": "key"}` | a key the chart does not take | `key` |
| `{"event": "resize"}` | its size changes | `cols`, `rows` |

## Ladder

A ladder (a DOM, depth of market) lists prices down the middle, the
highest at the top. Bid sizes are on the left, ask sizes on the right,
and each size sits on a bar as long as its share of the largest level.
The best bid and the best ask are drawn as buy and sell rows. ▶ points
at the last trade's price. Your working orders sit in the outer columns
in blue (info). The top line gives the spread and the size on each side.
The ladder stays centred on the last trade (on the inside market while
there is none) until the cursor moves.

| field | is |
|-------|----|
| `bids` | the bid levels, `[[price, size], ...]` (or `{"price", "size"}`), in any order |
| `asks` | the ask levels, the same way |
| `tick` | the price step: with one, every step between the lowest and highest level gets a row |
| `last`, `last_size` | the last trade (`null`: none) |
| `orders` | your working orders: `[{"side": "buy", "price": 99.5, "qty": 100}, ...]` |
| `title`, `decimals` | as for candles (decimals default from the tick) |
| `clear` | `true`: forget the book, the orders and the last trade first |

A side given replaces that side. Each side takes at most 1,000 levels.

```json
{"title": "Ladder · AAPL", "tick": 0.01, "bids": [[190.49, 300], [190.48, 1200]], "asks": [[190.50, 500], [190.51, 900]], "last": 190.50}
```

| keys | do |
|------|----|
| `j` `k`, ↓ ↑ | the cursor a price down or up |
| `c` | back to the last trade, following it |
| `+` `-` | a lot more or less in the next order |
| `b`, `s` | ask for a buy or a sell at the cursor's price |
| `x` | ask to cancel your orders at the cursor's price |
| Enter | pick the price |

The ladder places no orders itself. `b` and `s` tell the source, and
the source says what is working with `orders`. The `events` stream:

| event | when | with |
|-------|------|------|
| `{"event": "order"}` | `b` or `s` | `side` (`buy` or `sell`), `price`, `qty` |
| `{"event": "cancel"}` | `x` | `price` |
| `{"event": "pick"}` | Enter | `price` |
| `{"event": "key"}`, `{"event": "resize"}` | as for candles | |

## Commands

For `:` or `pane.run`: `key KEYS` presses keys in the pane, as if
typed. A chart also takes `newest`, and a ladder `centre`. `pane.list`
reports each pane's lines read, the last line refused and why, and the
chart's candle count and last price, or the ladder's best bid, best ask
and number of orders. `pane.read` gives the chart's candles or the
ladder's rows as tab-separated text.

## Performance

Lines are parsed on the writer's thread before the pane is locked, so
a frame never waits on parsing, and they are read even with no client
drawing. A pane is redrawn only when a line came in. Drawing shows up
in the instrumentation as the spans `candles.draw` and `ladder.draw`.
