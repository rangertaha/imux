"""An example extension: a live board of the session's panes, drawn in a
feed pane (docs/extending.md). j/k move, Enter goes to the pane, r
redraws.

    ~/.config/imux/extensions/board.toml:
        description = "A live board of the panes"
        command = ["python3", "/path/to/examples/extensions/board.py"]
"""

import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from imux import Kernel  # noqa: E402

kernel = Kernel("board", capabilities=["feed-panes"])
pane, screen = kernel.feed_pane("board")
selected = 0
rows = []


def draw():
    """The board: one line a pane, the selected one reversed."""
    global rows
    rows = [listed for listed in kernel.call("pane.list") if listed["pane"] != pane]
    lines = ["\x1b[2J\x1b[H\x1b[1m imux panes\x1b[0m  (j/k, Enter goes, r redraws)", ""]
    for at, listed in enumerate(rows):
        status = listed.get("status") or {}
        doing = status.get("running") or ("exited" if status.get("exited") else "idle")
        views = ", ".join(listed.get("views") or []) or "shown nowhere"
        line = " {:>3}  {:<30.30} {:<14.14} {}".format(listed["pane"], listed["title"], doing, views)
        lines.append("\x1b[7m" + line + "\x1b[0m" if at == selected else line)
    screen.sendall("\r\n".join(lines).encode())


def key(data):
    global selected
    if data["pane"] != pane:
        return
    if data["key"] in ("j", "Down"):
        selected = min(selected + 1, max(len(rows) - 1, 0))
    elif data["key"] in ("k", "Up"):
        selected = max(selected - 1, 0)
    elif data["key"] == "Return" and rows:
        kernel.call("pane.focus", pane=rows[selected]["pane"])
    draw()


draw()
kernel.on("pane.key", key)
kernel.on("pane.opened", lambda _: draw())
kernel.on("pane.closed", lambda _: draw())
kernel.on("pane.title", lambda _: draw())
kernel.on("pane.exited", lambda _: draw())
kernel.run()
