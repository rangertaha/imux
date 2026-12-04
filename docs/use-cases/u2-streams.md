---
title: "U2: streams between tasks"
---

# U2: streams between tasks

```mermaid
flowchart LR
  produce[produce: make test] -- stdout --> filter[filter: grep -i fail]
  produce -- stderr --> errors[(file:errors.log)]
  filter -- output, match FAIL --> console([printed])
  subgraph gate[started together, at a gate]
    produce
    filter
  end
```

Every pane has streams: `output`, `input`, `events`, `stdout` and
`stderr` apart, and channels of any name. A plan's `[[pipe]]`s join
tasks' streams; the tasks joined start at a gate, and the gate opens only
once every reader listens, so nothing is lost.

```toml
[task.produce]
run = "make test 2>&1"
[task.filter]
run = "grep -i fail"

[[pipe]]
from = "produce.stdout"
to = "filter.input"
eof = true              # filter's input ends when produce's output does
[[pipe]]
from = "filter.output"
to = "-"
match = "FAIL"
```

Outside plans, any program connects:

```console
$ imux stream -t dev -p 2 output | tee build.log
$ echo 'make test' | imux stream -t dev -p 2 input
$ imux stream -t dev -p 2 events
```

<div class="cast" data-src="../casts/streams.cast"></div>

One pane counts; the other reads its `output` stream and keeps the lines
with a 5 (the command it was typed, echoed, too: the stream is what the
pane shows).

Read more: [Streams](../extending.md#streams).
