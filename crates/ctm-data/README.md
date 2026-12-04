# ctm-data

Live data for [ctm](https://github.com/rangertaha/imux/tree/main/crates/ctm), an i3-style tiling framework for terminal
interfaces, on [tokio](https://tokio.rs).

- **Typed rows** (`cell`): cells (text, number, time, bool, list, empty)
  in a schema's order, read by place; text and rows shared, so copying a
  row never allocates.
- **Changes** (`store`): a source says what changed (reset, upsert,
  delete); the rows are kept as it says, each change saying what it did.
- **JSON** (`json`): objects as rows, nested fields flattened, dates and
  moments read as times.
- **Pace** (`pace`): a background feed works only as often as its pane is
  seen: often with the focus, less without, not at all while not drawn,
  and again the moment it shows.
- **Sources and feeds** (`source`): a source reads every row
  and, where it can, follows the changes; a feed runs one on tokio,
  paced, a whole read merged as the changes it comes to.
- **Waking** (`waker`): background work wakes the application's loop
  when it lands, so nothing polls.

MIT OR Apache-2.0.
