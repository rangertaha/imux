# Benchmarks

Each script starts a session of the binary it is given, attaches a client
to it inside a detached tmux (`tmux -L perf`, so drawing is measured too),
and drives it through `imux mcp` (`mcp.py`). Sessions live in a temporary
folder (or `$BENCH_DIR`), apart from yours.

- `throughput.py IMUX`: output into one pane at 200×50 (`seq`, base64,
  coloured words): wall time and the server's CPU and memory.
- `load.py IMUX [PANES]`: idle, every pane printing 100 lines a second,
  every pane flooding: the server's CPU, memory, and how fast it answers.

`make bench` runs both on a release build. They need python3 and tmux.

`gate.py IMUX` is what CI runs (`make perf-gate`): twelve idle panes,
a million lines through one, typing through the client with 24 other
panes printing, judged by the server's own `session.metrics` (idle CPU,
the flood's time, draw p95, key-to-frame p99, memory); the server's
memory per pane of each kind (terminal, iterm, table, feed), and what it
grows by over three rounds of ten opened and closed, which shows a leak
in one kind; then FDC3 with 50 panes on 10 channels: a
frame with their colours drawn against one without (600 frames each),
and 1000 broadcasts through `imux mcp`'s `broadcast_context`, their time
and the server's CPU for each. `GATE_ONLY=fdc3` runs that part alone. Its limits are loose, to catch a change that
makes imux several times slower on a shared machine; each can be set by
environment (`GATE_FLOOD_S=10`).
