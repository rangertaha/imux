# Settings

Each setting is a line of the config (`statusbars focused`), and
`:set NAME VALUE` changes it while you work (`:set` alone lists them
with their values now). How the config is read is in
[config](../guide/config.md).

<!-- Made from i3tui's page: make i3tui-reference -->

| setting | does | values | default |
|---|---|---|---|
| `theme` | The colours: one of the built-in themes | `i3tui`, `tron`, `amber`, `mono`, `light`, `bootstrap-dark`, `bootstrap-light`, `i3tui-cb`, `harbor`, `ember`, `moss`, `dusk`, `glacier`, `saffron`, `orchid`, `slate`, `ink`, `cinder`, `lagoon`, `aurora`, `copper`, `midnight`, `pine`, `nebula`, `rust`, `cobalt`, `paper`, `linen`, `chalk`, `sand`, `mint`, `frost`, `blossom` | `tron` |
| `statusbars` | The status line: one for the screen above the command line or on its row, every pane's, the focused one's, or none | `screen`, `line`, `all`, `focused`, `off` | `line` |
| `lines` | How borders are drawn: rounded corners, square ones (middle), or at the screen's edge | `rounded`, `middle`, `edge` | `middle` |
| `timezone` | The zone times are shown in: local (the system's), UTC, an offset (+05:30) or a zone's name (America/New_York) | see what it does | `local` |
| `os` | The system you type on, for its keys (a client over SSH; IMUX_OS wins) | `nix`, `win`, `mac` | the system the app runs on |
| `glyphs` | The symbols drawn: Unicode, the Windows console fonts' (basic), or ASCII (IMUX_GLYPHS wins) | `unicode`, `basic`, `ascii` | `unicode`; `basic` on `win` |
| `option_as_alt` | On a Mac, Option's characters read as the Alt keys bound | `on`, `off` | `off` |
| `focus_wrapping` | A focus key past the edge stays (no) or goes round (yes) | `yes`, `no` | `no` |
| `workspace_auto_back_and_forth` | `workspace N`, and a move there, naming the one showing stays (no) or goes to the one before (yes) | `yes`, `no` | `no` |
| `focus_border` | The focused pane marked by its lines, or closed on all four sides (box) | `box`, `lines` | `box` |
| `focus_lines` | The focused pane's lines: heavy, thin or double | `heavy`, `thin`, `double` | `heavy` |
| `name_chip` | A pane's name on its top line | `on`, `off` | `on` |
| `mode_chip` | The mode's letter in a pane's top left corner | `on`, `off` | `off` |
| `compact` | A pane too small to use drawn compact, not whole | `on`, `off` | `on` |
| `numbers` | A terminal's line numbers | `on`, `off` | `off` |
| `node_numbers` | A node's place on its title, tab and corner | `on`, `off` | `off` |
| `confirm_kill` | Closing a pane or a workspace by hand asks first: y closes, n or Esc keeps it | `on`, `off` | `on` |
| `hints` | The start hint and tips on the command line | `on`, `off` | `off` |
| `operator` | The operator: what you do, learned, to rank and suggest | `on`, `off` | `on` |
| `speculate` | Your likely next action's work done early | `on`, `off` | `on` |
| `desktop-notices` | Notices shown on the desktop too | `on`, `off` | `on` |
| `input-history` | Everything typed and pasted into terminals kept, to find again | `on`, `off` | `on` |
| `default_pane` | What a new pane is: a terminal, or an iterm | `terminal`, `iterm` | `terminal` |
| `iterm_editor` | Whose line editor an iterm's box is: the host's, or the shell's | `host`, `shell` | `host` |
| `timeoutlen` | How long a key waits for the next of a sequence: milliseconds, or a time (400ms, 1s, 1s 500ms) | see what it does | `400` |
| `min_width` | The fewest cells across every pane's inside, 1 to 500 | see what it does | `1` |
| `min_height` | The fewest lines down every pane's inside, 1 to 500 | see what it does | `1` |
| `editor` | The editor notes and scripts open in: a command, or none for $VISUAL, $EDITOR, then nvim, vim, vi, nano | see what it does | `none` |

**Next:** [commands](commands.md), or the [keys](../keys.md).
