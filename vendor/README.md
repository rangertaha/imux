# Vendored crates

## vt100 0.18.1

[vt100](https://crates.io/crates/vt100) (MIT, `vt100/LICENSE`), patched in
through `[patch.crates-io]` in the workspace's `Cargo.toml`. Each change is
marked "imux's patch" in the code, and all are in `vt100.patch`:

- **A scrolled row is reused, not allocated** (`Grid::scroll_up`): a row
  that falls off a full scrollback is reset and comes back as the screen's
  new blank row.
- **A reset clears only what was written** (`Row::used`): every cell from
  `used` on is blank, so scrolling a short line clears its few cells, not
  the row's whole width. Every write to a cell goes through `Row`, which
  keeps the mark.
- **Printable ASCII is written in one row lookup** (`Screen::text`,
  `Row::set_ascii`): short of the last column, with nothing wide in the
  way; the rest (a wrap, a wide or combining character) as before.
- **No panic next to a character made wide in the last column**
  (`Screen::text_cleanup`): U+FE0F can widen a narrow character after it
  was placed in the last column, leaving no cell after it; 0.18.1 unwrapped
  that cell and panicked (on a pane's reader thread, with any program's
  output). Found by fuzzing the patched crate against 0.18.1.
- **A screen is walked row by row** (`Screen::visible_cells`): a draw
  finds each row once; `Screen::cell` found the row again for each cell
  (a 200×50 screen: 234 → 47 µs).
- **The cursor is reported as xterm reports it** (`Screen::cursor_reported`):
  for a cursor position report, counted from the scroll region's top in
  origin mode, and at the last column (not past it) after a write there.
- **Lines moved are counted** (`Screen::scrolled`): every row pushed into
  the scrollback, so copy mode follows its lines even where a full
  scrollback lets its oldest go and keeps the view's offset.
- **Numberings are counted** (`Screen::epoch`): the scrollback cleared
  (`CSI 3 J`, `clear`) or the terminal reset (`ESC c`) numbers the lines
  anew, so copy mode drops places kept in the old numbering.
- **REP repeats no more than the screen holds** (`Screen::rep`): more
  only scrolls the same character by, and 64 KB of `CSI 65535 b` held the
  parser for seconds (7 s at 80×24; 0.47 s now).
- **A blanked cell takes the attributes in use** (`Grid::set_blank`, set
  wherever the screen changes its grid): scrolling (a line feed at the
  bottom, `CSI S`, `CSI T`, `ESC M`), inserting and deleting lines and
  characters fill with the background in use, as an erase already did:
  the background-colour erase `xterm-256color` says the terminal does.
- **Tab stops can be set and cleared** (`Screen::hts`, `Screen::tbc`):
  `ESC H` sets one where the cursor is, `CSI g` clears it and `CSI 3 g`
  clears every one; a tab goes to the next (every eighth column until a
  program sets its own).

Measured on 30 MB at 120×40, scrollback 2000 (scrollback 0 in brackets),
in ns a byte, 0.18.1 → patched: line feeds alone 405 → 61 (161 → 47);
printable characters alone 22 → 10; `seq` 72 → 47 (43 → 23); 55-byte lines
33 → 17 (26 → 14); coloured lines 27 → 17 (22 → 12). In a session (a
release build, `IMUX_PROFILE=1`), a pane flooded by `seq` parses 57 MB/s
where it parsed 28.

The changes were checked against 0.18.1 on 30,000 random inputs (text,
wide and combining characters, cursor moves, inserts and deletes, erases,
scroll regions, the alternate screen; screens 2×2 to 11×31, scrollback 0,
3 and 50): the same screen, cursor and scrollback wherever 0.18.1 runs,
and no panic in the 132 inputs where it panics. `make test` runs the
crate's own tests too.

Rows in the scrollback are kept at the screen's width, so a pane's
scrollback costs up to 32 bytes × columns × lines; imux keeps 2000 lines by
default (`set $scrollback N` in its config).

To update: copy the new release over `vt100/`, then apply `vt100.patch`
(regenerate it with `diff -ru` against the registry copy).

## libp2p-swarm 0.48.0

[libp2p-swarm](https://crates.io/crates/libp2p-swarm) (MIT), patched in
the same way, for `imux-mesh`. The one change is in its `Cargo.toml`
(`libp2p-swarm.patch`): its dependency on `wasm-bindgen-futures`, used on
wasm targets only, is pinned exactly (`=0.4.58`, so `js-sys =0.3.85`),
which no version of `js-sys` SurrealDB 4 (`imux-store`) accepts; one
workspace has one lock file, so the pin is relaxed to `0.4.58`. Nothing
else is changed, and imux builds no wasm target. Drop the patch when a
libp2p release no longer pins it.

## libp2p-stream 0.5.0-alpha

[libp2p-stream](https://crates.io/crates/libp2p-stream) (MIT), patched in
the same way, for `imux-mesh`'s pane streams, channels and runs. The one
change (`libp2p-stream.patch`, marked "imux's patch"): **inbound streams
wait in a backlog** (`INBOUND_BACKLOG`, 64 a protocol) for the node to
take them. 0.5.0-alpha handed them over through `mpsc::channel(0)`, one
slot, and dropped a stream that came while the one before it was not yet
taken ("Channel is full"), unread: two streams in one poll of the swarm
(two runs at once from one machine) lost one, which its opener saw as
"sending stopped by peer". Only a flood past the backlog is dropped now,
and imux-mesh opens a stream dropped unread again. `tests/lib.rs`'s
`a_burst_of_streams_waits_to_be_taken` opens 32 at once before any is
taken (it fails on 0.5.0-alpha); `make test` runs the crate's tests.

To update: copy the new release over `libp2p-stream/`, then apply
`libp2p-stream.patch`. Drop the patch when a release buffers them.
