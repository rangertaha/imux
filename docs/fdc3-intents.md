# FDC3 intents

A pane or a program raises an intent with a context; the one handler that takes it does the work and answers ([how FDC3 works](fdc3.md)).

![ViewChart raised from a row, told to its handler, its result sent back](diagrams/fdc3-intents.svg)

A handler declares the intents it takes, and for which context types.
A handler is a pane, or an app (a service or script, by name). Each is
an instance of the session's agent: a pane's number is its pane number,
and an app gets one of its own, above every pane's. A raise goes to the
one handler that takes the intent with that context's type, and is
answered at once with its id (a UUID) and the handler, as
`{"appId": ..., "instanceId": ...}`. If several take it, a chooser
opens on the client, listing each pane by its title, number and
channel, and each app by name. The raise is answered with no handler
and `"choosing"`, the apps offered. The handler picked is told the
intent, and the pane that raised it hears `raised` with the handler. A
chooser closed without a pick ends the raise: `fdc3.raised` says
`UserCancelled`, and `imux fdc3 raise --wait` fails with it. Name a
handler with `--to-pane` or `--to-app` to skip the chooser. A raise
nothing takes is refused with `NoAppsFound`.

The handler's result comes later. It is a context, or nothing:

```sh
$ imux fdc3 add ViewChart fdc3.instrument          # this pane handles it
$ imux fdc3 add --app charts ViewChart             # app "charts" handles it, any type
$ imux fdc3 intents --type fdc3.instrument         # who takes what
$ imux fdc3 raise ViewChart '{"type": "fdc3.instrument", "id": {"ticker": "MSFT"}}' --wait 10
$ imux fdc3 result 3f2a… '{"type": "fdc3.chart", "instruments": []}'   # the handler answers
$ imux fdc3 raised 3f2a…                           # a raise as it stands
```

`fdc3.raised` gives the result as `{"context": ...}`. A pane's intents
go when the pane closes; a raise it had not answered fails with
`IntentHandlerRejected`. A raise's result is kept for ten minutes.

## Starting a handler

When no running pane or app takes an intent, the config can say what to
start for it:

```
intent ViewChart fdc3.instrument {
    run "chart-cli --fdc3"
}
```

The context types after the intent's name are optional: without any, the
block is for every type. Each block is an app in the agent's app
directory, named by its intent (`ViewChart`, then `ViewChart-2` for a
second block of that intent). A raise no handler takes runs the command
in a new pane beside the raising pane, on the raiser's channel and in
its folder. The raise is answered at once with `"launching"` (the
block's app), `"pane"` (the new pane's number) and no handler. The
program takes it by declaring the intent like any handler
(`imux fdc3 add ViewChart fdc3.instrument`); the raise is then told to
it, and the raising pane hears `raised`. A raise made while the handler
is still starting waits on the same pane: a block starts one program at
a time. Once it has declared the intent, raises go straight to it. A
handler that ends (its pane closed) before it declares the intent, or
does not declare it within 30 seconds, ends the raise with
`IntentDeliveryFailed`; the next raise starts the block
again, whether or not the first pane is still open. A raise that names
its handler (`--to-pane`, `--to-app`) never starts one. When several
blocks take the intent and context's type, the first written is used.

## Across the desktop

When i3tui's desktop-wide agent runs ([how FDC3 works](fdc3.md)), the
session is one app on it, `imux`, and intents cross both ways.

Every intent the session handles is declared there as `imux`'s, with
the context types its handlers take (all of them, when one takes any):
those its panes and apps declare and those its `intent` blocks start a
handler for. One no pane, app or block handles any more is taken back.
A program on the desktop that raises one reaches the session, where it
is raised as if raised there with no raising pane: the one handler
takes it, or the person picks, or the block starts its program. The
handler's result goes back to the desktop. A raise that fails in the
session (cancelled, nothing started in time, its pane closed) goes back
as an error saying why, such as `IntentHandlerRejected` or
`IntentDeliveryFailed`, which the desktop program's raise hears.

A raise in the session that nothing in it takes goes to the desktop
instead of failing with `NoAppsFound`. The session's own handlers always
come first. It is answered at once with an id, no handler and
`"desktop": true`; a pane that raised it from a table row hears
`raised` with the desktop app that took it, and `unraised` with why if
none did (`NoAppsFound` from the desktop too). `fdc3.raised` and
`imux fdc3 raise --wait` give its result as they do for one raised in
the session, and the result is published on `fdc3.result.ID`. When
several desktop apps take it, the chooser lists them (marked
`desktop`).

A raise never goes round: one that came from the desktop is never sent
back to it, even if nothing in the session takes it after all, and the
session is never offered its own raise. Another imux session is a
different `imux` on the desktop, and can take it.

If the desktop agent goes away, raises waiting on it fail
(`IntentDeliveryFailed`, or `IntentHandlerRejected` once a handler had
it). The session looks for it again every ten seconds while it handles
an intent, and declares its intents again when it is back.
