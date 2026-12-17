# Settings

Each setting is a line of the config (`statusbars focused`), and
`:set NAME VALUE` changes it while you work (`:set` alone lists them
with their values now). How the config is read is in
[config](../guide/config.md).

<!-- Made from the code (Config::settings): BLESS=1 cargo test -p ctm-core reference -->

| setting | does | values | default |
|---|---|---|---|
| `theme` | The colours: a built-in palette, or a theme file's | `tron`, `amber`, `mono`, `light` | `tron` |
| `statusbars` | The status line: one for the screen above the command line, every pane's, the focused one's, or none | `screen`, `all`, `focused`, `off` | `screen` |
| `lines` | How borders are drawn: rounded corners, square ones (middle), or at the screen's edge | `rounded`, `middle`, `edge` | `rounded` |
| `os` | The system you type on, for its keys (a client over SSH; IMUX_OS wins) | `nix`, `win`, `mac` | the system imux runs on |
| `glyphs` | The symbols drawn: Unicode, the Windows console fonts' (basic), or ASCII (IMUX_GLYPHS wins) | `unicode`, `basic`, `ascii` | `unicode`; `basic` on `win` |
| `option_as_alt` | On a Mac, Option's characters read as the Alt keys bound | `on`, `off` | `off` |
| `focus_wrapping` | A focus key past the edge stays (no) or goes round (yes) | `yes`, `no` | `no` |
| `focus_border` | The focused pane marked by its lines, or closed on all four sides (box) | `box`, `lines` | `lines` |
| `focus_lines` | The focused pane's lines: heavy, thin or double | `heavy`, `thin`, `double` | `heavy` |
| `name_chip` | A pane's name on its top line | `on`, `off` | `on` |
| `mode_chip` | The mode's letter in a pane's top left corner | `on`, `off` | `off` |
| `compact` | A pane too small to use drawn compact, not whole | `on`, `off` | `on` |
| `numbers` | A terminal's line numbers | `on`, `off` | `off` |
| `node_numbers` | A node's place on its title, tab and corner | `on`, `off` | `off` |
| `confirm_kill` | Closing a pane by hand asks first: y closes, n or Esc keeps it | `on`, `off` | `on` |
| `hints` | The start hint and tips on the command line | `on`, `off` | `off` |
| `operator` | The operator: what you do, learned, to rank and suggest | `on`, `off` | `on` |
| `speculate` | Your likely next action's work done early | `on`, `off` | `on` |
| `desktop-notices` | Notices shown on the desktop too | `on`, `off` | `on` |
| `input-history` | Everything typed and pasted into terminals kept, to find again | `on`, `off` | `on` |
| `default_pane` | What a new pane is: a terminal, or an iterm | `terminal`, `iterm` | `terminal` |
| `iterm_editor` | Whose line editor an iterm's box is: imux's, or the shell's | `imux`, `shell` | `imux` |
| `timeoutlen` | How long a key waits for the next of a sequence: milliseconds, or a time (400ms, 1s) | see what it does | `400` |
| `min_width` | The fewest cells across every pane's inside, 1 to 500 | see what it does | `1` |
| `min_height` | The fewest lines down every pane's inside, 1 to 500 | see what it does | `1` |
| `editor` | The editor notes and scripts open in: a command, or none for $VISUAL, $EDITOR, then nvim, vim, vi, nano | see what it does | `none` |

**Next:** [commands](commands.md), or the [keys](../keys.md).
