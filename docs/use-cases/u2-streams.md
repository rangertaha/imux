# U2: streams between tasks

![make test's stdout through grep to the screen, its stderr to errors.log](../diagrams/use-case-u2-streams.svg)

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

![imux: streams, recorded](../casts/streams.svg)

One pane counts; the other reads its `output` stream and keeps the lines
with a 5 (the command it was typed, echoed, too: the stream is what the
pane shows).

Read more: [Streams](../extending.md#streams).
