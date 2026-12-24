# Performance

`vendor/vt100` patches the terminal emulator so a scrolled line reuses
the row that falls off the scrollback instead of allocating one, and the
server draws at most 60 frames a second however fast output arrives.
Measured against tmux 3.5a, a client attached at 200×50 (`make bench`
runs imux's side, `bench/README.md`):

| output into one pane | imux: wall / server CPU | tmux: wall / server CPU |
|----------------------|-------------------------|-------------------------|
| `seq 1 2000000`      | 2.1 s / 2.3 s           | 1.8 s / 1.5 s           |
| 50 MB of base64      | 1.7 s / 1.8 s           | 2.7 s / 2.1 s           |
| 200k coloured words  | 1.4 s / 0.7 s           | 1.7 s / 0.8 s           |

Idle, a session takes no CPU; 24 panes printing 100 lines a second each
take 14% of a core, and the server answers a client in under 3 ms
meanwhile. A pane's scrollback costs up to 32 bytes a cell (2000 lines of
200 columns: 13 MB).

## Metrics

The server counts what it costs, always and cheaply: frames and the time
each took to draw, how long input waits for the frame that shows it
(p50, p95, p99, max over the last 512), bytes read from programs and sent to
clients, messages handled, its memory and CPU time, and each pane's
bytes and parse time. `session.metrics` answers with them; every ten
seconds they are published as `metrics.sample`, which `imux store` keeps
for a week.

```console
$ imux call session.metrics
{"fps":31.2,"draw_us":{"count":512,"p50":180,"p95":610,"p99":1500,"max":2400},
 "input_to_frame_us":{"count":40,"p50":900,"p95":4100,"p99":5800,"max":6200},
 "bytes_in":5231200,"bytes_out":812000,"rss_kb":21400,"cpu_ms":1830,
 "panes":[{"pane":1,"bytes_in":5230000,"parse_us":91000,"epoch":0}, …], …}
```

The `metrics` command (debug builds) shows the finer debug book in a
floating pane.

## Instrumentation: the architecture as a graph

Every part of the architecture is a node of a graph, timed where it runs:
a turn of the server's loop (`imux.turn`) and each of its phases
(`imux.msg.input`, `imux.kernel`, `imux.scripts`, `imux.draw`), a key
(`i3tui.key`), a frame (`i3tui.render`) and its parts (`i3tui.tiling`, each
pane's `i3tui.pane`, `i3tui.bar`, `i3tui.overlay`), each command run
(`i3tui.command`, its action the detail) and pane action (`i3tui.act`), each
host command (`imux.host`), a pane drawn for a preview (`i3tui.shot`), a
terminal's output parsed (`imux.term.parse`, on its reader's thread):
the latency of commands, actions and nodes, by name. Each span knows the span it
ran inside, so the spans are the graph's calls: `imux.draw` → `i3tui.render`
→ `i3tui.pane`.

It is compiled into every build and switched at run time: on in a debug
build or with `IMUX_PROFILE=1`, off in a release one, where a span costs
one load of a flag (no clock read, no allocation). `:instrument on`
(or `off`, or alone to toggle) switches it in a running session, a
release one too, to catch a slowness where it happens.

While on, the spans are published every second as `perf.spans`, every
one with its parent, node and path; `imux store` keeps them (6 hours by
default, `--perf-hours`) and grows the graph from them in its database:
each node a `perf_node`, each parent-to-child call a `perf_calls` edge
counting the calls and their time. It answers:

```console
$ imux call perf.graph '{"since":"10m"}'        # each node: calls, total, p50, p95, max µs; each edge
$ imux call perf.hot '{"since":"1h","limit":20}'   # the slowest spans, each with its path
$ imux call perf.compare '{"window":"10m","before":"1h"}'   # each node now against an hour ago
```

Each reads at most the newest 100,000 spans of its window (`perf.graph`
says `"capped": true` when the window held more), and a call is stopped
after ten seconds rather than holding the store.

An AI agent asks the same through the MCP server (`perf_graph`,
`perf_hot`, `perf_compare`, [mcp](mcp.md)): to find what to make faster,
and to see that a change did. A part of the code is instrumented with
`i3tui::trace::span("node.name")` (or `span_with`, its detail made only
while recording), held until the work is done.

A detail never holds what a person typed or sent: a key's span has none
(in INPUT a key may be a password's), a command's is its action
(`focus`, `pane`), never its arguments, a pane is named by its number,
not the name it was given. Details are kept by the store and read back
by `perf.hot`, so only names fixed in the code, numbers and sizes go in.
