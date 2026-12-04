---
title: Performance
---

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

### Metrics

The server counts what it costs, always and cheaply: frames and the time
each took to draw, how long input waits for the frame that shows it
(p50, p95, max over the last 512), bytes read from programs and sent to
clients, messages handled, its memory and CPU time, and each pane's
bytes and parse time. `session.metrics` answers with them; every ten
seconds they are published as `metrics.sample`, which `imux-store` keeps
for a week.

```console
$ imux call session.metrics
{"fps":31.2,"draw_us":{"count":512,"p50":180,"p95":610,"max":2400},
 "input_to_frame_us":{"count":40,"p50":900,"p95":4100,"max":6200},
 "bytes_in":5231200,"bytes_out":812000,"rss_kb":21400,"cpu_ms":1830,
 "panes":[{"pane":1,"bytes_in":5230000,"parse_us":91000}, …], …}
```

The `metrics` command (debug builds) shows the finer debug book in a
floating pane.
