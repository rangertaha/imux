# Vendored crates

vt100, rune and libp2p-stream are path dependencies of `imux` and
`imux-mesh`, renamed `imux-vt100`, `imux-rune` and `imux-libp2p-stream`
(each `Cargo.toml`'s `name`, `description` and `repository`, and a note
at the top of its `README.md`) and published to crates.io under those
names before the crates that use them, so `cargo install imux` builds
against the patches. Their code keeps the original names (`use vt100::…`).
The `.patch` files hold the code changes only, not the rename; after an
update, rename again. libp2p-swarm's patch touches wasm targets only and
stays a `[patch.crates-io]`: a published `imux-mesh` uses libp2p-swarm
as released.

## vt100 0.18.1

[vt100](https://crates.io/crates/vt100) (MIT, `vt100/LICENSE`), a path
dependency of `imux` (published as `imux-vt100`). Each change is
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
- **Lines moved are counted** (`Screen::scrolled`): every row scrolled
  off the main screen's top, kept in the scrollback or not (a small one,
  or none), so copy mode follows its lines even where a full scrollback
  lets its oldest go and keeps the view's offset. A reset (`ESC c`)
  keeps the count.
- **The main screen is read whatever is shown** (`Screen::main_rows`,
  `Screen::main_scrollback_len`, `Screen::main_cursor_position`): a
  command's output, counted in the main screen's rows, is read from it
  while an editor shows the alternate screen.
- **Numberings are counted** (`Screen::epoch`): the scrollback cleared
  (`CSI 3 J`, `clear`) or the terminal reset (`ESC c`) numbers the lines
  anew, so copy mode drops places kept in the old numbering.
- **REP repeats no further than the line's end** (`Screen::rep`), as
  tmux repeats: a program repeats a run within a line, and each `CSI b`
  then costs at most a row. 0.18.1 repeated all 65535 (64 KB of `CSI
  65535 b`: 7 s at 80×24); capped at a screen (round one), a 4 KB slice
  still took up to 1.5 s; now 40–60 µs at 200×1000.
- **A blanked cell takes the background in use** (`Grid::set_blank`,
  set wherever the screen changes its grid; `Attrs::erased`): scrolling
  (a line feed at the bottom, `CSI S`, `CSI T`, `ESC M`), inserting and
  deleting lines and characters, and the erases (`CSI J`, `CSI K`, `CSI
  X`) fill with the background colour alone, not its underline, inverse
  or other modes (0.18.1's erases took them all): the background-colour
  erase `xterm-256color` says the terminal does, as xterm and tmux do it.
- **Tab stops can be set and cleared** (`Screen::hts`, `Screen::tbc`):
  `ESC H` sets one where the cursor is, `CSI g` clears it and `CSI 3 g`
  clears every one; a tab goes to the next (every eighth column until a
  program sets its own). The first set or cleared fills in every eighth
  as far as any width, so a screen widened later still has them; with a
  wrap pending, the last column is the cursor's. The stops are a bitset
  (8 KB), so the first set or clear costs a fill, not 8191 inserts.
- **CHT and CBT** (`CSI n I`, `CSI n Z`: `Screen::cht`, `Screen::cbt`)
  move forward and back by tab stops; 0.18.1 ignored them. A tab with a
  wrap pending leaves the cursor, so what follows goes on the next row
  (as xterm and tmux), not over the last column.
- **RI above the scroll region moves up and scrolls nothing**
  (`Grid::row_dec_scroll`): only at the region's top does `ESC M`
  scroll it.
- **DECSTBM homes to the screen's top** (`Grid::set_scroll_region`), to
  the region's only in origin mode.
- **A character widened on the bottom row is kept** (`Screen::text`):
  U+FE0F after a character in the last column of the bottom row
  scrolls the screen, and the character is moved from the row it
  scrolled up to (`Grid::col_wrap` says how far), not lost.
- **Modes 1047 and 1048**: 1047 is the alternate screen as 47, cleared
  on leaving (as xterm); 1048 saves and restores the cursor (DECSC,
  DECRC).
- **vte without `std`** (`Cargo.toml`): vt100's `std` no longer turns
  on vte's, which keeps an OSC string in a `Vec` without limit (`ESC ]
  0 ;` never ended grew the process by all that followed); without it
  vte keeps 1024 bytes at most.
- **Each screen saves its own attributes with the cursor**
  (`Grid::save_cursor`): `ESC 7` on the alternate screen no longer
  overwrites what entering it (`CSI ? 1049 h`) saved for the main one.
- **A screen is at least two columns wide** (`Size::least`, in
  `Grid::new` and `Grid::set_size`, so `Parser::new` and every resize):
  at one column a character widened by U+FE0F left the cursor past a
  cell that is not there, and a combining character after it panicked;
  a combining character with no cell before the cursor is now left out
  rather than unwrapped.
- **VPA honours origin mode** (`Grid::row_set`): `CSI n d` counts from
  the scroll region's top and stays in it, as `CSI H` does.
- **Edits with a wrap pending act on the last column**
  (`Grid::edit_pos`): `CSI K`, `CSI X`, `CSI P` and `CSI @` right after a
  write to the last column change that column, as xterm; 0.18.1 did
  nothing (the cursor is kept one past it).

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

[libp2p-swarm](https://crates.io/crates/libp2p-swarm) (MIT, `libp2p-swarm/LICENSE`, rust-libp2p's own: its crates ship none), patched in
through `[patch.crates-io]` in the workspace's `Cargo.toml`, for
`imux-mesh`. The one change is in its `Cargo.toml`
(`libp2p-swarm.patch`): its dependency on `wasm-bindgen-futures`, used on
wasm targets only, is pinned exactly (`=0.4.58`, so `js-sys =0.3.85`): one workspace has
one lock file, so every other crate's `js-sys` (chrono's, at 0.3.107)
would be held back to it. The pin is relaxed to `0.4.58`. Nothing
else is changed, and imux builds no wasm target. Drop the patch when a
libp2p release no longer pins it.

## libp2p-stream 0.5.0-alpha

[libp2p-stream](https://crates.io/crates/libp2p-stream) (MIT, `libp2p-stream/LICENSE`, rust-libp2p's own), a path
dependency (published as `imux-libp2p-stream`) of `imux-mesh`'s pane streams, channels and runs. The one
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

To update: copy the new release over `libp2p-stream/` (keeping `LICENSE`), then apply
`libp2p-stream.patch`. Drop the patch when a release buffers them.

## rune 0.14.2

[rune](https://crates.io/crates/rune) (MIT OR Apache-2.0, `rune/LICENSE-MIT`),
the scripting language of `init.rn` and the plugins, a path dependency
of `imux` (published as `imux-rune`). Each change is marked "imux's patch", all in `rune.patch`:

- **One budget, however a script is called back** (`runtime::budget`):
  `budget::acquire` moved the thread's budget into the running virtual
  machine's guard and left `usize::MAX` meanwhile, so a closure a native
  function called back (`v.sort_by(|a, b| loop {})`, `iter().map`) ran in
  a machine of its own without limit and held the session for ever. The
  guard now takes from the thread's budget itself: every instruction,
  nested or not, counts.
- **Native loops take from the budget too** (`budget::step`): each item
  a native function takes from an iterator (`Caller::call`, which
  `count`, `nth`, `fold`, `find` and the rest go through, and
  `Value::protocol_next`, `_next_back`, `_nth_back`, which the adapters
  and `collect` go through) and each node compared, ordered or hashed
  (`Deeper::vm`) takes a step, failing as the virtual machine does when
  it is spent. They took none, so `(0..).iter().count()`, or a list
  holding the same list twice at each of 60 levels compared with itself
  (2^60 nodes, nothing allocated, 60 deep), ran on for hours whatever the
  budget. `src/tests/imux_budget.rs` runs each under a budget.
- **A deadline besides the budget** (`budget::with_deadline`): an
  instruction counts the same however long it takes, so a native call
  doing much (`contains` over a 64 MiB string, 13 ms) 200,000 times
  within ten million instructions held the thread for minutes. Past the
  deadline the budget is spent, as when its instructions are; the clock
  is looked at once in 64 instructions or steps, so it costs nothing and
  overruns by under a second. imux gives a script's `main` 20 s and a
  callback 2 s.
- **Values are followed 256 levels deep at most** (`runtime::value`'s
  `Deeper`): comparing (`==`, `<`, `cmp`), hashing, formatting (`{:?}`,
  `{}`) and serializing recursed as deep as a value went, so a list
  holding itself (`let v = []; v.push(v); v == v`) went until the stack
  was gone and took the process with it. Past 256 they fail.
- **A block ending in its own variable keeps its value**
  (`compile::v1::assemble::block`): as a closure's body or a function's
  last expression, `{ let v = [1, 2]; v }` handed back the variable's
  place, which the block's end cleared: an empty value (`cannot serialize
  empty values`). Its value now has a place outside the block.

`tests/` and the crate's `[[test]]`s are as published, with
`src/tests/imux_budget.rs` added; `benches/` is left out. `make test`
runs the crate's `imux_budget` tests. To update: copy the new release
over `rune/` (without `benches/`), then apply `rune.patch` (regenerate it
with `diff -ruN -x LICENSE-MIT -x benches -x target -x Cargo.lock`
against the registry copy). Drop each change a release makes.
