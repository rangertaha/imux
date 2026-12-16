# FDC3: context channels and intents

imux has a small FDC3 desktop agent. Panes share **contexts** (a JSON
object with a `type`, such as an instrument) over **channels**. They
also raise **intents** (`ViewChart`) that another pane, or a program,
handles. A table pane takes part without any setup. Any program can
take part through `imux fdc3`, the `fdc3.*` methods, or the bus.

Nothing runs until something uses it. A session that never touches
FDC3 does no work for it.

## Channels

The config's `channel` blocks define the channels (name, colour,
description). Without any, imux uses FDC3's eight. The session can add,
edit and delete channels (the channels pane below, or
`fdc3.channel.add`, `.edit` and `.remove`). From the first change on,
the session's list is used and the config's is not. With the store
running ([extensions](services.md)), that list is kept and given to
every later session as its store starts; `fdc3.channel.reset` goes back
to the config's and forgets it. A deleted channel
loses its contexts, and its panes leave it. A pane is on one
channel or on none. The pane is kept on it with the session, and its
idle border takes the channel's colour. `$mod+c` opens the pane's
settings, where a channel is picked from a list.

```sh
$ imux fdc3 channels                 # each with its id, name, colour and panes
$ imux fdc3 join red                 # this pane (or -p N) on the red channel
$ imux fdc3 broadcast '{"type": "fdc3.instrument", "id": {"ticker": "AAPL"}}'
$ imux fdc3 context                  # the channel's newest context
$ imux fdc3 context fdc3.instrument  # its newest of one type
$ imux fdc3 listen                   # what this pane is told, a JSON line each
$ imux fdc3 leave
```

A broadcast is kept as the channel's newest context of its type. It is
told to every *other* pane on the channel. A pane that joins later is
told the channel's newest context, as FDC3's joining does.

## Intents

A handler declares the intents it takes, and for which context types.
A handler is a pane, or an app (a service or script, by name). A raise
goes to the one handler that takes the intent with that context's type.
If several do, a chooser opens on the client, listing each pane by its
title, number and channel, and each app by name. Its id is answered at
once with `"choosing": true` and no handler. The handler picked is told
the intent, and the pane that raised it hears `raised` with the
handler. A chooser closed without a pick ends the raise: `fdc3.raised`
says `"no handler was chosen"`, and `imux fdc3 raise --wait` fails with
it. Name a handler with `--to-pane` or `--to-app` to skip the chooser.
The handler's result comes later.

```sh
$ imux fdc3 add ViewChart fdc3.instrument          # this pane handles it
$ imux fdc3 add --app charts ViewChart             # app "charts" handles it, any type
$ imux fdc3 intents --type fdc3.instrument         # who takes what
$ imux fdc3 raise ViewChart '{"type": "fdc3.instrument", "id": {"ticker": "MSFT"}}' --wait 10
$ imux fdc3 result 7 '{"shown": true}'             # the handler answers raise 7
$ imux fdc3 raised 7                               # a raise as it stands
```

A pane's intents go when the pane closes. A raise's result is kept for
ten minutes.

### Starting a handler

When no running pane or app takes an intent, the config can say what to
start for it:

```
intent ViewChart fdc3.instrument {
    run "chart-cli --fdc3"
}
```

The context types after the intent's name are optional: without any, the
block is for every type. A raise no handler takes runs the command in a
new pane beside the raising pane, on the raiser's channel and in its
folder. The raise is answered at once with `"launching"` (the new
pane's number) and no handler. The program takes it by declaring the
intent like any handler (`imux fdc3 add ViewChart fdc3.instrument`);
the raise is then told to it, and the raising pane hears `raised`. A
raise made while the handler is still starting waits on the same pane,
whatever its context's type: a block starts one program at a time.
Once it has declared the intent, raises go straight to it. A handler
that does not declare the intent within 30 seconds ends the raise, and
`fdc3.raised` says why; while its pane stays open, a raise for that
block is refused, said why, never another pane started for it. Close
the pane to have the next raise start it again. A raise that names its handler (`--to-pane`,
`--to-app`) never starts one. The first `intent` block that takes the
intent and context's type is the one used.

## How a pane is told

Everything a pane is told comes on its `events` stream, as one JSON
line per message (`imux stream -p N events`):

| kind | when | with |
|------|------|------|
| `context` | a context was broadcast on its channel, or it joined one | `channel`, `context`, `from` (the pane that broadcast it, or null) |
| `intent` | an intent was raised to it | `id`, `intent`, `context`, `from` |
| `raised` | an intent its table row raised was taken | `id`, `handler`, `choosing` (true: no handler until the person picks one; a second `raised` names it) |
| `unraised` | an intent its table row raised was not taken | `intent`, `why` |

Each line is `{"event": "fdc3", "kind": …, "pane": N, …}`. The same line
is published on `fdc3.pane.N` when something subscribes to that topic.
A pane's component that says `"fdc3": true` in its report is also told
by its command `fdc3 JSON`.

An app is told its intents on `fdc3.app.NAME`. Each channel's contexts
also go out on `fdc3.context.CHANNEL`, and each result on
`fdc3.result.ID`. Only the session publishes `fdc3.*` topics.

## Tables

A [table pane](table.md) takes part with no setup:

* Enter on a row with a `context` broadcasts it on the pane's channel.
* An action with an `intent` raises it with the row's context. Its
  source is told how that went (`raised` or `unraised`). The source
  still gets the `action` event, so it can do the work itself when
  nothing handles the intent.

`examples/market/market.py` puts its quote tables and order book on the
red channel, and makes the order book the handler of `fdc3.ViewChart`.
A quote picked turns the book over the channel, and Chart (`a w`) turns
it through the intent. `make demo` shows both.

## The channels pane

`:open channels` (or `pane.open {"kind": "channels"}`) opens a pane that
shows the agent in two tables. Tab switches between them, and `r` fills
them again.

![The channels pane between two of the market's tables, both on the Red channel](img/channels.svg)

* **Channels**: each channel's name, its panes, the type of the last
  context broadcast on it, its description, colour and id. Enter goes
  to its first pane. Its actions (`a`): `e` edits its name, colour and
  description in a form that starts with what is there; `n` adds a
  channel; `d` deletes it once the form says yes; `o` goes to its pane.
* **Intents**: each declared intent, its handler and the context types
  it takes. Enter goes to a pane handler. `a x` takes the intent from
  its handler.

The pane is filled when what it shows changes: a channel changed or
joined, a new context type broadcast, an intent added or removed. A
session with no channels pane open does no work for it. Its commands
`tab` and `key KEYS` drive it from a script, and `pane.read` gives the
shown table as text.

## The methods

`fdc3.channels`, `fdc3.channel.add`, `fdc3.channel.edit`,
`fdc3.channel.remove`, `fdc3.channel.load`, `fdc3.channel.reset`,
`fdc3.join`, `fdc3.leave`, `fdc3.current`,
`fdc3.broadcast`, `fdc3.context`, `fdc3.intent.add`,
`fdc3.intent.remove`, `fdc3.intents`, `fdc3.raise`, `fdc3.result` and
`fdc3.raised`. Their parameters are in [extending](extending.md) and in
`imux call --list`. A call about a pane names it with `pane`, or with
`terminal` (a program's `IMUX_TERMINAL`). Without either, the call is
about the focused pane.

## Limits

A channel keeps its newest 64 context types. The agent holds at most
1024 declared intents and 256 raises' results. A context is at most
1 MiB of JSON. There are at most 256 channels, and a channel's id and
name are at most 64 characters.
