"""Writes docs/reference/settings.md and commands.md from i3tui's pages of
the same names, which its own tests keep as its code has them: imux's
settings and commands are i3tui's, but for the links and a few words.

    python3 docs/reference/i3tui.py [path/to/i3tui]     (make i3tui-reference)
"""

import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
I3TUI = Path(sys.argv[1]) if len(sys.argv) > 1 else HERE.parents[2] / "i3tui"

WORDS = [
    ("[the config file](../customize/config.md)", "[config](../guide/config.md)"),
    ("[the overlays page](../layout/tiling-overlays.md#command-line)", "[the bar](../guide/bar.md)"),
    ("(../customize/keys.md)", "(../keys.md)"),
    ("Every command of i3tui's own:", "Every command of imux's own:"),
    ("sent from outside through the host.", "sent from outside (`imux cmd …`)."),
    ("i3tui's own", "imux's own"),
    # imux's default over i3tui's (DEFAULTS, main.rs).
    ("| `rounded`, `middle`, `edge` | `rounded` |", "| `rounded`, `middle`, `edge` | `middle` |"),
    ("`focused`, `off` | `screen` |", "`focused`, `off` | `line` |"),
    ("| `box`, `lines` | `lines` |", "| `box`, `lines` | `box` |"),
]

for name in ("settings", "commands"):
    page = (I3TUI / f"docs/reference/{name}.md").read_text()
    page = re.sub(r"<!-- Made from the code .*? -->", "<!-- Made from i3tui's page: make i3tui-reference -->", page)
    for theirs, ours in WORDS:
        page = page.replace(theirs, ours)
    # A page of i3tui's that the book lacks would be a dead link here.
    for link in re.findall(r"\]\(([^)#:]+\.md)", page):
        if not (HERE / link).exists():
            sys.exit(f"{name}.md links to {link}, which the book lacks: add it to WORDS")
    (HERE / f"{name}.md").write_text(page)
