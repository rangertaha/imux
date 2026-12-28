# FDC3 in panes

How a pane takes part: what it is told, how a table joins in with no setup, and the pane that shows the agent itself.

## How a pane is told

Everything a pane is told comes on its `events` stream, as one JSON
line per message (`imux stream -p N events`):

| kind | when | with |
|------|------|------|
| `context` | a context was broadcast on its channel, or it joined one | `channel`, `context`, `from` (the pane that broadcast it, or null) |
| `intent` | an intent was raised to it | `id`, `intent`, `context`, `from` |
| `raised` | an intent its table row raised was taken | `id` (a UUID), `handler` (`{appId, instanceId}`), `choosing` (true: no handler until the person picks one; a second `raised` names it), `launching` (the `intent` block's app started for it: likewise), `desktop` (true: sent to the desktop-wide agent, nothing in the session taking it; likewise) |
| `unraised` | an intent it raised was not taken: at once, or after a `raised` that named no handler yet (the person picked none, the app started for it ended or took too long, the desktop had none) | `intent`, `why`, and `id` when it had waited |

Each line is `{"event": "fdc3", "kind": …, "pane": N, …}`. The same line
is published on `fdc3.pane.N` when something subscribes to that topic.
A pane's component that says `"fdc3": true` in its report is also told
by its command `fdc3 JSON`.

An app is told its intents on `fdc3.app.NAME`. Each channel's contexts
also go out on `fdc3.context.CHANNEL`, and each result on
`fdc3.result.ID`. Only the session publishes `fdc3.*` topics.

## Apps in a pane

An app that speaks FDC3 through i3tui's client (`i3tui_fdc3::Client`)
joins the session's agent when it is started in a pane, with no change
of its own. The session answers on a socket with the desktop-wide
agent's protocol, and its panes are started with the path in
`$I3TUI_FDC3_SOCKET`, where the client looks.

The app is on its pane's channel. Moving the pane moves the app, and an
app that joins a channel takes its pane there, border and all. Other
panes see what it broadcasts and raises as `from` its pane, which is not
told its own app's contexts. An intent the app handles can be raised to
the pane's number (`--to-pane`). Two apps in one pane hear each other.

With the desktop-wide agent running too, an app in a pane still joins
only the session, and its contexts and intents cross to the desktop as
a pane's do. `findIntent` answers with the session's handlers, then the
desktop's; a desktop that has not said within two seconds is left out. A
raise that names no app goes to the session's handlers when it has any,
and to the desktop's when it has none.

An app can start an `intent` block's program with `open`, by the block's
name (`ViewChart`), and give it a context: the program gets it with its
first context listener for that type, within 30 seconds, whatever name
it joins by. A name no `intent` block has goes to the desktop-wide agent,
which opens the app from its own directory, outside the session.

* The pane is found by the app's process, on Linux. Elsewhere, and for
  a program whose environment was cleared (`sudo`, `env -i`), the app
  joins with no pane, on no channel until it joins one.
* A program over ssh or in a container does not reach the socket.
* `i3tui-fdc3` run in a pane speaks to the session, not the desktop. To
  start the daemon itself from a pane, name its socket:
  `i3tui-fdc3 -socket "$XDG_RUNTIME_DIR/i3tui/fdc3.sock"`.

## Tables

A [table pane](table.md) takes part with no setup:

* Enter on a row with a `context` broadcasts it on the pane's channel.
* A context told on its channel by another pane moves its cursor to
  the first row shown with the same context: one type, and an
  identifier both have with the same value (a `ticker`, an `ISIN`).
  Tables on one channel follow each other, on any workspace, shown or
  not. Nothing is broadcast back, and a table with no such row stays
  where it is. `pane.list` says each table's row (`status.row`).
* An action with an `intent` raises it with the row's context. Its
  source is told how that went (`raised` or `unraised`). The source
  still gets the `action` event, so it can do the work itself when
  nothing handles the intent.

`examples/market/market.py` puts all its tables on the red channel,
and makes the order book the handler of `fdc3.ViewChart`. A quote
picked turns the book over the channel and moves the other tables to
the same instrument; Chart (`a w`) turns the book through the intent.
`make demo` shows both.

![Six tables on two workspaces following one row picked, over the red channel](casts/markets.svg)

## The channels pane

`:open channels` (or `pane.open {"kind": "channels"}`) opens a pane that
shows the agent in two tables, each worked as [a table pane](table.md)
is. Tab or a click on its name switches between them, and `r` fills them
again.

![The channels pane between two of the market's tables, both on the Red channel](img/channels.svg)

* **Channels**: each channel's name, its panes, the type of the last
  context broadcast on it, its description, colour and id. Enter goes
  to its first pane. Its actions (`a`): `e` edits its name, colour and
  description in a form that starts with what is there; `n` adds a
  channel; `d` deletes it once the form says yes (Enter, Down, Enter,
  then Ctrl+s); `o` goes to its pane.
* **Intents**: each declared intent, its handler and the context types
  it takes. Enter goes to a pane handler. `a x` takes the intent from
  its handler.

The pane is filled when what it shows changes: a channel changed or
joined, a new context type broadcast, an intent added or removed. A
session with no channels pane open does no work for it. Its commands
`tab` and `key KEYS` drive it from a script, and `pane.read` gives the
shown table as text.
