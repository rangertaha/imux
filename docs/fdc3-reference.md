# FDC3 methods and limits

Every FDC3 call there is, and what the agent holds at most.

## The methods

`fdc3.channels`, `fdc3.channel.add`, `fdc3.channel.edit`,
`fdc3.channel.remove`, `fdc3.channel.load`, `fdc3.channel.reset`,
`fdc3.join`, `fdc3.leave`, `fdc3.current`,
`fdc3.broadcast`, `fdc3.context`, `fdc3.intent.add`,
`fdc3.intent.remove`, `fdc3.intents`, `fdc3.raise`, `fdc3.result` and
`fdc3.raised`. Their parameters are in [extending](extending.md) and in
`imux call --list`. A call about a pane names it with `pane`, or with
`terminal` (a program's `IMUX_TERMINAL`). Without either, the call is
about the focused pane. Answers name the agent's `instance`: a pane's
is its number, an app's is above every pane's (from 2^32, and from 2^33
one connected to [the session's socket](fdc3-panes.md#apps-in-a-pane)). Raise ids are
UUIDs, and a handler is `{"appId", "instanceId"}`. Errors are FDC3's
names where it has one (`NoAppsFound`, `UserCancelled`,
`IntentDeliveryFailed`).

## Limits

A channel keeps its newest 64 context types. The agent holds at most
1024 instances, 256 intents declared by each, and 256 raises' results. A context is at most
1 MiB of JSON. There are at most 256 channels, and a channel's id and
name are at most 64 characters.

At most 512 apps are connected to the session's socket at once. A line
from one is at most 2 MiB. An app is hung up on when 4096 lines or
16 MiB wait for it to read them, or when it takes none for 10 seconds
while some wait.
