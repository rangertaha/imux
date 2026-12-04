"""An example extension that replaces a built-in: a finder over the
panes' titles and screens, in a floating feed pane. Type to search,
Up/Down choose, Enter goes, Escape closes.

    ~/.config/imux/config:
        service finder off            # the built-in steps aside

    ~/.config/imux/extensions/finder.toml:
        description = "A finder of my own"
        command = ["python3", "/path/to/examples/extensions/finder.py"]

It registers `find2`, bound to $mod+Shift+f in place of the built-in.
"""

import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from imux import Kernel  # noqa: E402

kernel = Kernel("finder", capabilities=["commands", "feed-panes"])
state = {"pane": None, "screen": None, "query": "", "at": 0, "found": []}


def search():
    """Every pane whose title or screen holds the query, in order."""
    query = state["query"].lower()
    found = []
    for listed in kernel.call("pane.list"):
        if listed["pane"] == state["pane"]:
            continue
        text = kernel.call("pane.read", pane=listed["pane"])["text"]
        lines = [line for line in text.splitlines() if query in line.lower()]
        if query in listed["title"].lower() or lines:
            found.append((listed["pane"], listed["title"], lines[-1].strip() if lines else ""))
    state["found"] = found
    state["at"] = min(state["at"], max(len(found) - 1, 0))


def draw():
    lines = ["\x1b[2J\x1b[H\x1b[1m find:\x1b[0m " + state["query"] + "\x1b[7m \x1b[0m", ""]
    for at, (pane, title, line) in enumerate(state["found"][:20]):
        row = " {:>3} {:<24.24} {}".format(pane, title, line)
        lines.append("\x1b[7m" + row + "\x1b[0m" if at == state["at"] else row)
    state["screen"].sendall("\r\n".join(lines).encode())


@kernel.method("command.find2")
def find2(params, role):
    if state["pane"] is not None:
        return None
    pane, screen = kernel.feed_pane("find")
    kernel.call("command.run", line="floating toggle")
    state.update(pane=pane, screen=screen, query="", at=0)
    search()
    draw()
    return None


def close():
    kernel.call("pane.close", pane=state["pane"])
    state["screen"].close()
    state.update(pane=None, screen=None)


def key(data):
    if data["pane"] != state["pane"]:
        return
    name = data["key"]
    if name == "Escape":
        close()
        return
    if name == "Return":
        if state["found"]:
            target = state["found"][state["at"]][0]
            close()
            kernel.call("pane.focus", pane=target)
        return
    if name == "Up":
        state["at"] = max(state["at"] - 1, 0)
    elif name == "Down":
        state["at"] = min(state["at"] + 1, max(len(state["found"]) - 1, 0))
    elif name == "BackSpace":
        state["query"] = state["query"][:-1]
        search()
    elif len(name) == 1:
        state["query"] += name
        search()
    elif name == "Space":
        state["query"] += " "
        search()
    draw()


kernel.call("command.register", name="find2", help="find panes by title or screen")
kernel.call("keys.bind", keys="$mod+Shift+f", command="find2")
kernel.on("pane.key", key)
kernel.run()
