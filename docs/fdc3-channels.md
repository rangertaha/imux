# FDC3 channels

Panes share contexts over channels: what one pane broadcasts, every other pane on its channel is told ([how FDC3 works](fdc3.md)).

![A quote broadcast on the red channel, told to the other panes on it](diagrams/fdc3-channels.svg)

The config's `channel` blocks define the channels (name, colour,
description). Without any, imux uses FDC3's eight. The config read
again (`:reload`, or the file edited) brings its channels in at once,
unless the session has its own list. The session can add,
edit and delete channels ([the channels pane](fdc3-panes.md#the-channels-pane), or
`fdc3.channel.add`, `.edit` and `.remove`). From the first change on,
the session's list is used and the config's is not. With the store
running ([extensions](services.md)), that list is kept and given to
every later session as its store starts; `fdc3.channel.reset` goes back
to the config's and forgets it. A channel gone (deleted, or not among
the channels a reload, a reset or the store's list brings back) loses its
contexts, and its panes leave it. A pane is on one
channel or on none. The pane is kept on it with the session, and its
idle border takes the channel's colour. `$mod+c` opens the pane's
settings, where a channel is picked from a list.

```sh
$ imux fdc3 channels                 # each with its id, name, colour and instances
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
