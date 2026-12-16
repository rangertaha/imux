# FDC3 intents

A pane or a program raises an intent with a context; the one handler that takes it does the work and answers ([how FDC3 works](fdc3.md)).

![ViewChart raised from a row, told to its handler, its result sent back](diagrams/fdc3-intents.svg)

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

## Starting a handler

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
