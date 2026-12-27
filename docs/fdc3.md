# FDC3: what it is and how it works

FDC3 is an open standard, kept by [FINOS](https://fdc3.finos.org), for
apps on one desktop to work together without knowing each other. It
began on trading desks: a trader picks a stock in one app, and the
chart, the news and the order ticket in three other apps, from three
other vendors, turn to it. None of them calls another. Each speaks to a
**desktop agent**, which passes on what one says to the others that
listen.

Each session has a desktop agent: i3tui's, embedded in the server. Its
panes are the apps. A table, a chart, a script's pane or any program in
a terminal can take part, and so can programs outside the session
through `imux fdc3` and the `fdc3.*` methods. An app built on i3tui's
FDC3 client finds the agent by itself when it is started in a pane
([apps in a pane](fdc3-panes.md#apps-in-a-pane)). A session that never
touches FDC3 does no work for it.

When i3tui's desktop-wide agent runs (the `i3tui-fdc3` daemon, on the
`$I3TUI_FDC3_SOCKET` the session was started with, or
`$XDG_RUNTIME_DIR/i3tui/fdc3.sock`), the session
joins it as one app, `imux`, the first time a pane joins a channel, a
context is broadcast or an intent is declared (or as it starts, when
the config has `intent` blocks). Contexts then pass both ways on the
user channels of the same id: what the session broadcasts goes to the
desktop, and what other programs broadcast there reaches the panes on
that channel. Intents cross too: the desktop's programs can raise the
intents the session's panes handle, and a raise nothing in the session
takes goes to the desktop ([intents](fdc3-intents.md#across-the-desktop)).
With no daemon, the session's agent works alone; it looks again at most
every ten seconds.

## The three ideas

**A context** is what is talked about: a JSON object with a `type`, such
as an instrument, a contact or an order.

```json
{"type": "fdc3.instrument", "name": "Apple", "id": {"ticker": "AAPL"}}
```

FDC3 names the common types (`fdc3.instrument`, `fdc3.contact`,
`fdc3.organization`, `fdc3.order`…), so apps that never met agree on
what an instrument looks like. imux takes any type; the standard's are
the ones its examples use.

**A channel** is a group of panes that follow each other. A pane joins
one channel, or none, and its border takes the channel's colour. When a
pane broadcasts a context, every other pane on its channel is told it.
A pane that joins later is told the channel's newest context, so it
catches up at once.

![A quote broadcast on the red channel, told to the other panes on it](diagrams/fdc3-channels.svg)

**An intent** asks for something to be done with a context, whoever does
it: `ViewChart`, `ViewNews`, `StartChat`. A pane or a program declares
which intents it handles, and for which context types. A raise goes to
the one handler that takes it; if several do, you choose; if none does,
the config can say what to start. The handler's result comes back to
the pane that raised it.

![ViewChart raised from a row, told to its handler, its result sent back](diagrams/fdc3-intents.svg)

Channels say "this is what I'm looking at"; intents say "do this with
it". A channel tells many panes and expects no answer; an intent goes
to one handler and may get one.

## Trying it

`examples/market/market.py` makes up a market and shows both. Its quote
tables and order book join the red channel, and the order book handles
`ViewChart`:

```sh
examples/market/market.py quotes book &
```

Pick a quote (Enter) and the book turns to it over the channel, and
every other table goes to that instrument's row. On a
quote, `a w` (the Chart action) raises `ViewChart`, and the book turns
to it through the intent. `:open channels` shows every channel, the
panes on it and the intents declared. `make demo` shows it all on its
tenth workspace.

From a shell, any pane can take part:

```sh
$ imux fdc3 join red
$ imux fdc3 broadcast '{"type": "fdc3.instrument", "id": {"ticker": "MSFT"}}'
$ imux fdc3 listen          # what this pane is told, a JSON line each
```

## What imux has of FDC3

- **User channels**: FDC3's eight, or the config's `channel` blocks,
  added to, edited and deleted from the session and kept by the store.
- **Contexts**: broadcast, the newest of each type kept per channel and
  told to a pane as it joins.
- **Intents**: handlers declared by panes and apps, raised by name with
  a context, a chooser when several take one, results sent back, and a
  handler started from the config when none is running.

The rest of this section: [channels](fdc3-channels.md),
[intents](fdc3-intents.md), [how a pane takes part](fdc3-panes.md), and
[every method and limit](fdc3-reference.md).

```{toctree}
:hidden:

Channels <fdc3-channels>
Intents <fdc3-intents>
In panes <fdc3-panes>
Reference <fdc3-reference>
```
