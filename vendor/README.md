# Vendored crates

vt100 is a path dependency of `imux`, renamed `imux-vt100` (its
`Cargo.toml`'s `name`, `description` and `repository`, and a note at the
top of its `README.md`) and published to crates.io under that name before
imux, so `cargo install imux` builds against the patch. Its code keeps the
original name (`use vt100::…`). The `.patch` file holds the code changes
only, not the rename; after an update, rename again.

Rune, patched too, is i3tui's: `i3tui-rune`, in its `vendor/rune`.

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
- **A character cut between two reads is kept for the next**
  (`Parser::process`): vte 0.15 given `я да` with its first character in two
  lost the space.
- **Erases to the screen's end are kept** (`Screen::erased`), with the row
  each began on: what is there now is new.
- **U+FFFD and a soft hyphen take a column** (`WrappedScreen::print`,
  `Screen::calculate_width`), as programs count them.
- **Focus reports are a mode** (`CSI ? 1004 h`, `Screen::focus_reports`),
  for imux to send them.
- **What a narrower screen hides comes back** (`Row::resize_kept`): the
  main screen's lines keep their ends when it is made wider again, and in
  the scrollback, unless written to since.
- **A line that wrapped is one line at any width** (`Row::joins`): made
  wider, or as wide again, its rows still go on into each other, unless
  written to since. A row whose end a narrower screen hides goes on into
  none, as shown.
- **A full line keeps its last character past a resize**
  (`Grid::set_size`): the wrap it waited for is still to come, where
  0.18.1 put the cursor back on the character. A cursor a narrower
  screen moves goes back once it is as wide again, whether it hid any
  of the line or not.
- **The cursor stops at the scroll region's far edge from outside it too**
  (`Grid::row_inc_clamp`, `Grid::row_dec_clamp`), and a backspace after the
  last column with wrapping off goes back from that column.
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
  vte keeps `OSC_BYTES` at most (`Parser`), 16 KiB: its own 1024 is
  less than a long command line takes percent-encoded.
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
- **More text styles** (`CSI m`): an underline of any style (`4:3`) and a
  double one (`21`) are underlines, `4:0` none; struck-out text (`9`) is
  kept (`Cell::strike`); an underline's colour (`58`) is passed over, its
  numbers no longer read as attributes; a colour's form with a colour space
  (`38:2::r:g:b`) is read.
- **Insert mode** (`CSI 4 h`, `CSI 4 l`): what is written moves the rest of
  its row on, where 0.18.1 wrote over it.
- **The alternate screen opens with the cursor where it was** (`CSI ? 1049
  h`), as xterm, not at the top left.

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
