# ctm-widgets

Widgets for [ctm](https://github.com/rangertaha/imux/tree/main/crates/ctm), an i3-style tiling framework for terminal
interfaces, drawn in ctm's theme. Each is a pure model, tested without a
terminal or a clock, and a [ratatui](https://ratatui.rs) widget that draws
it; most are also ctm `Widget`s, pane parts with their keys.

- **Input:** a form, a text area with vim's keys, choices (checkboxes,
  a radio group, toggles, a multi-select list), a date and a range
  picker.
- **Display:** a list, a record's fields, a tree, a log viewer, a text
  and Markdown reader with search, a JSON inspector, a timeline,
  sparklines.
- **Charts:** lines and bars with a cursor's tooltip, zoom and pan; a
  histogram.
- **Files:** a three-column (Miller) browser, a file's preview, code
  highlighted by its language, images inline.
- **Feedback:** toasts, dialogs, a gauge, a spinner, progress bars, a
  task panel, a countdown timer in seven-segment digits.
- **Access:** a login (a name, a passphrase typed hidden), a lockout
  after wrong tries that counts down and doubles each time, a logout
  confirm with a countdown.

Features: `markdown` (on by default) reads Markdown; `highlight` colours
code with syntect; `images` draws images with ratatui-image, the
protocol read from the environment (never asked of the terminal);
`passphrase` keeps the login's passphrases as Argon2 hashes.

Each module's documentation (`cargo doc -p ctm-widgets`) says what it
draws and its keys.

```console
$ make example NAME=gallery      # every widget, a tab each
$ make example NAME=feedback
$ make example NAME=input
$ make example NAME=progress
$ make example NAME=timeline
$ COUNTDOWN=90 make example NAME=countdown
```

GPL-3.0-or-later.
