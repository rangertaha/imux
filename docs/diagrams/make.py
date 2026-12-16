"""The book's diagrams, drawn as SVG: one style for all of them, the
screenshots' (a dark card, the teal of the focus, keys as chips).

    python3 docs/diagrams/make.py      # or: make diagrams

Each function below is one diagram, written to docs/diagrams/NAME.svg.
Change one here and run it again; the files are committed, so the book
builds without Python running this.
"""

import re
from html import escape
from pathlib import Path

OUT = Path(__file__).resolve().parent

BG = "#14161b"
BOX = "#1d2128"
EDGE = "#3a404a"
TEXT = "#e0e2ea"
DIM = "#8b949e"
TEAL = "#8cf8f7"
GREEN = "#39ff14"
AMBER = "#d29922"
BLUE = "#58a6ff"
CHIP = "#262b33"
GROUP = "#171a20"   # the fill of a group of boxes
RED = "#ff5f57"     # a window's close dot; what failed
SANS = "system-ui, -apple-system, 'Segoe UI', Roboto, 'Noto Sans', Arial, sans-serif"
MONO = "'JetBrains Mono', 'SF Mono', ui-monospace, Menlo, Consolas, monospace"


class Svg:
    """An SVG being drawn: shapes added in order, written once."""

    def __init__(self, width, height, title):
        self.width, self.height, self.title = width, height, title
        self.parts = []

    def add(self, part):
        self.parts.append(part)
        return self

    def box(self, x, y, w, h, label="", sub="", edge=EDGE, fill=BOX, size=15, rx=8, dash=False):
        dashed = ' stroke-dasharray="5 4"' if dash else ""
        self.add(
            f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{rx}" fill="{fill}" '
            f'stroke="{edge}" stroke-width="1.5"{dashed}/>'
        )
        if label:
            cy = y + h / 2 + (-(size * 0.35) if sub else size * 0.35)
            self.text(x + w / 2, cy, label, size=size, weight=600)
        if sub:
            self.text(x + w / 2, y + h / 2 + 15, sub, size=12, fill=DIM)
        return self

    def text(self, x, y, words, size=14, fill=TEXT, weight=400, anchor="middle", mono=False):
        family = MONO if mono else SANS
        self.add(
            f'<text x="{x}" y="{y}" font-family="{family}" font-size="{size}" '
            f'font-weight="{weight}" fill="{fill}" text-anchor="{anchor}">{escape(words)}</text>'
        )
        return self

    def chip(self, x, y, key, anchor="middle", fill=TEAL):
        """A key, as the docs show one: `x` centred on x, its baseline y."""
        w = 10 + 8 * len(key)
        left = {"middle": x - w / 2, "start": x, "end": x - w}[anchor]
        self.add(
            f'<rect x="{left}" y="{y - 15}" width="{w}" height="21" rx="5" fill="{CHIP}" '
            f'stroke="#4f5258" stroke-width="1"/>'
        )
        self.text(left + w / 2, y, key, size=13, fill=fill, mono=True)
        return w

    def arrow(self, points, color=DIM, dash=False, both=False, width=1.6):
        path = " ".join(f"{'M' if i == 0 else 'L'}{x},{y}" for i, (x, y) in enumerate(points))
        marker = "url(#tip-teal)" if color == TEAL else "url(#tip)"
        start = f' marker-start="{marker}"' if both else ""
        dashed = ' stroke-dasharray="5 4"' if dash else ""
        self.add(
            f'<path d="{path}" fill="none" stroke="{color}" stroke-width="{width}"{dashed} '
            f'marker-end="{marker}"{start}/>'
        )
        return self

    def curve(self, x1, y1, cx, cy, x2, y2, color=DIM):
        marker = "url(#tip-teal)" if color == TEAL else "url(#tip)"
        self.add(
            f'<path d="M{x1},{y1} Q{cx},{cy} {x2},{y2}" fill="none" stroke="{color}" '
            f'stroke-width="1.6" marker-end="{marker}"/>'
        )
        return self

    def write(self, name):
        tips = "".join(
            f'<marker id="{mid}" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" '
            f'markerHeight="7" orient="auto-start-reverse"><path d="M0,0 L10,5 L0,10 z" fill="{c}"/></marker>'
            for mid, c in (("tip", DIM), ("tip-teal", TEAL))
        )
        svg = (
            f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {self.width} {self.height}" '
            f'width="{self.width}" height="{self.height}" role="img" aria-label="{escape(self.title)}">'
            f"<title>{escape(self.title)}</title><defs>{tips}</defs>"
            f'<rect width="{self.width}" height="{self.height}" rx="14" fill="{BG}"/>'
            + "".join(self.parts)
            + "</svg>\n"
        )
        (OUT / f"{name}.svg").write_text(svg)


def screen(svg, x, y, w, h, label=""):
    """A terminal window: a frame with the three lights."""
    svg.box(x, y, w, h, fill="#0f1115", edge=EDGE, rx=8)
    for i, c in enumerate(("#ff5f57", "#febc2e", "#28c840")):
        svg.add(f'<circle cx="{x + 12 + i * 12}" cy="{y + 11}" r="3.5" fill="{c}"/>')
    if label:
        svg.text(x + w / 2, y + 15, label, size=11, fill=DIM)


def pane(svg, x, y, w, h, label="", focused=False, sub=""):
    svg.box(x, y, w, h, label, sub, edge=TEAL if focused else EDGE, size=13, rx=5)


def sessions():
    s = Svg(820, 330, "The server keeps sessions running; terminals attach and detach")
    s.text(410, 34, "One server, many sessions, any number of windows", size=17, weight=650)
    s.box(250, 70, 320, 220, edge=TEAL, fill="#171a20", rx=12)
    s.text(410, 96, "imux server", size=15, weight=650, fill=TEAL)
    s.text(410, 114, "keeps running when every window closes", size=12, fill=DIM)
    for i, (name, progs) in enumerate((("work", "vim · make · logs"), ("logs", "htop · tail -f"), ("0", "zsh"))):
        s.box(275, 130 + i * 50, 270, 40)
        s.text(291, 155 + i * 50, f"session {name}", size=14, weight=600, anchor="start")
        s.text(530, 155 + i * 50, progs, size=11, fill=DIM, anchor="end")
    for i, (label, verb, y) in enumerate((("terminal A", "imux attach -t work", 115), ("terminal B", "imux attach -t work", 205))):
        screen(s, 30, y - 25, 170, 70, label)
        s.text(115, y + 25, verb, size=11, fill=DIM, mono=True)
        s.arrow([(202, y + 5), (272, 150 if i == 0 else 152)], color=TEAL)
    screen(s, 620, 155, 170, 70, "terminal C")
    s.text(705, 205, "detached: E", size=11, fill=DIM, mono=True)
    s.arrow([(618, 190), (548, 250)], color=DIM, dash=True)
    s.text(410, 314, "Two windows on one session each keep their own view", size=12, fill=DIM)
    s.write("sessions")


def modes():
    s = Svg(820, 390, "COMMAND in the middle; i, v and r go to INPUT, VISUAL and RESIZE")
    s.text(410, 34, "Four modes: COMMAND arranges, INPUT types", size=17, weight=650)
    s.box(320, 140, 180, 70, "COMMAND", "the default · C", edge=TEAL, size=17)
    s.box(40, 145, 180, 60, "INPUT", "keys go to the program · I", size=16)
    s.box(600, 145, 180, 60, "VISUAL", "the tree, the scrollback · V", size=16)
    s.box(320, 280, 180, 60, "RESIZE", "grow and shrink · R", size=16)
    # Out along the top, back along the bottom.
    s.arrow([(318, 162), (222, 162)], color=TEAL)
    s.chip(270, 152, "i")
    s.arrow([(222, 190), (318, 190)])
    s.text(270, 210, "$mod+Esc", size=11, fill=DIM, mono=True)
    s.arrow([(502, 162), (598, 162)], color=TEAL)
    s.chip(550, 152, "v")
    s.arrow([(598, 190), (502, 190)])
    s.text(550, 210, "Esc", size=11, fill=DIM, mono=True)
    s.arrow([(390, 212), (390, 278)], color=TEAL)
    s.chip(368, 250, "r")
    s.arrow([(430, 278), (430, 212)])
    s.text(452, 250, "Esc", size=11, fill=DIM, mono=True, anchor="start")
    s.box(40, 280, 220, 60, "$mod+… keys", "i3's keys: work in every mode", size=14, dash=True)
    s.box(560, 280, 220, 60, "$mod+h j k l", "moves the focus, even in INPUT", size=14, dash=True)
    s.text(410, 372, "Teal: into a mode. Grey: back to COMMAND.", size=12, fill=DIM)
    s.write("modes")


def splits():
    s = Svg(820, 300, "b makes the next pane open to the right, s below")
    s.text(410, 34, "Where the next pane opens", size=17, weight=650)
    for i, (key, words, beside) in enumerate((("b", "beside: the next opens to the right", True), ("s", "below: the next opens underneath", False))):
        x = 40 + i * 400
        s.chip(x + 20, 72, key, anchor="start")
        s.text(x + 60, 72, words, size=13, anchor="start", fill=DIM)
        screen(s, x, 90, 340, 180)
        pane(s, x + 10, 115, 150, 145, "editor")
        if beside:
            pane(s, x + 170, 115, 75, 145, "", focused=True)
            pane(s, x + 255, 115, 75, 145, "new", sub="Return")
            s.arrow([(x + 232, 187), (x + 262, 187)], color=TEAL)
        else:
            pane(s, x + 170, 115, 160, 68, "", focused=True)
            pane(s, x + 170, 192, 160, 68, "new", sub="Return")
            s.arrow([(x + 250, 170), (x + 250, 196)], color=TEAL)
    s.write("splits")


def focus():
    s = Svg(820, 320, "h j k l move the focus; with Shift they move the pane")
    s.text(410, 34, "Moving around", size=17, weight=650)
    screen(s, 60, 60, 420, 230)
    pane(s, 72, 86, 130, 192, "left")
    pane(s, 212, 86, 130, 90, "up")
    pane(s, 212, 186, 130, 92, "here", focused=True)
    pane(s, 352, 86, 116, 192, "right")
    s.arrow([(236, 246), (200, 246)], color=TEAL)
    s.chip(232, 226, "h")
    s.arrow([(277, 204), (277, 174)], color=TEAL)
    s.chip(300, 196, "k")
    s.arrow([(318, 246), (354, 246)], color=TEAL)
    s.chip(322, 226, "l")
    rows = (
        ("h j k l", "move the focus (arrows too)"),
        ("H J K L", "move the pane that way"),
        ("$mod+h j k l", "the same, from any mode"),
        ("f", "fullscreen, and back"),
        ("Q   u", "close; undo the close"),
    )
    for i, (key, words) in enumerate(rows):
        y = 100 + i * 40
        s.chip(520, y, key, anchor="start")
        s.text(640, y, words, size=13, anchor="start", fill=TEXT)
    s.write("focus")


def tree():
    s = Svg(820, 360, "A workspace is a tree of containers; the panes are its leaves")
    s.text(410, 34, "The tree behind the screen", size=17, weight=650)
    nodes = {
        "ws": (200, 75, "workspace 1", TEAL),
        "h": (200, 145, "split: beside", EDGE),
        "a": (80, 225, "editor", EDGE),
        "v": (320, 225, "split: below", EDGE),
        "b": (240, 300, "shell", EDGE),
        "c": (400, 300, "logs", EDGE),
    }
    for a, b in (("ws", "h"), ("h", "a"), ("h", "v"), ("v", "b"), ("v", "c")):
        (x1, y1, _, _), (x2, y2, _, _) = nodes[a], nodes[b]
        s.arrow([(x1, y1 + 18), (x2, y2 - 18)])
    for x, y, label, edge in nodes.values():
        s.box(x - 65, y - 18, 130, 36, label, edge=edge, size=13, rx=18 if label in ("editor", "shell", "logs") else 8)
    screen(s, 500, 75, 290, 250, "what you see")
    pane(s, 512, 100, 130, 213, "editor")
    pane(s, 652, 100, 126, 100, "shell", focused=True)
    pane(s, 652, 210, 126, 103, "logs")
    s.text(640, 345, "a and A climb to the container and back", size=12, fill=DIM)
    s.write("tree")


def layouts():
    s = Svg(820, 290, "A container's panes split, tabbed, stacked, in a carousel, or floating")
    s.text(410, 34, "One container, five ways to show it", size=17, weight=650)
    ways = (("split", "e"), ("tabbed", "w"), ("stacked", "S"), ("carousel", "Space l z"), ("floating", "Shift+Space"))
    for i, (name, key) in enumerate(ways):
        x = 22 + i * 158
        screen(s, x, 60, 146, 150)
        top, left, w, h = 84, x + 8, 130, 118
        if name == "split":
            pane(s, left, top, 62, h, focused=True)
            pane(s, left + 68, top, 62, h)
        elif name == "tabbed":
            for t in range(3):
                s.box(left + t * 44, top, 42, 16, fill=TEAL if t == 0 else CHIP, edge=EDGE, rx=3)
            pane(s, left, top + 20, w, h - 20, focused=True)
        elif name == "stacked":
            for t in range(2):
                s.box(left, top + t * 19, w, 16, fill=CHIP, edge=EDGE, rx=3)
            pane(s, left, top + 38, w, h - 38, focused=True)
        elif name == "carousel":
            pane(s, left, top + 22, 34, h - 44)
            pane(s, left + w - 34, top + 22, 34, h - 44)
            pane(s, left + 22, top + 8, w - 44, h - 16, focused=True)
        else:
            pane(s, left, top, 62, h)
            pane(s, left + 68, top, 62, h)
            s.box(left + 22, top + 30, 86, 58, fill="#22303a", edge=TEAL, rx=5)
        s.text(x + 73, 236, name, size=14, weight=600)
        s.chip(x + 73, 266, key)
    s.write("layouts")


def workspaces():
    s = Svg(820, 280, "A session holds workspaces 1 to 10; digits switch, Shift+digit sends the pane")
    s.text(410, 34, "Workspaces: a screen each", size=17, weight=650)
    s.box(30, 70, 160, 170, "session work", "imux new -s work", edge=TEAL)
    for i in range(3):
        x = 230 + i * 190
        screen(s, x, 70, 170, 130, f"workspace {i + 1}")
        if i == 0:
            pane(s, x + 10, 94, 72, 96, focused=True)
            pane(s, x + 88, 94, 72, 96)
        elif i == 1:
            pane(s, x + 10, 94, 150, 96, "logs")
        else:
            pane(s, x + 10, 94, 150, 44)
            pane(s, x + 10, 146, 150, 44)
        s.chip(x + 85, 226, str(i + 1))
    s.box(216, 58, 588, 182, edge=EDGE, fill="none", rx=12, dash=True)
    s.arrow([(192, 155), (214, 155)], color=TEAL)
    s.text(410, 264, "1 … 0 switch;  Shift+1 … 0 send the focused pane there", size=12, fill=DIM)
    s.write("workspaces")


def key_layers():
    s = Svg(820, 300, "Three layers of keys: $mod from any mode, COMMAND's own, and the leader")
    s.text(410, 34, "Three layers of keys", size=17, weight=650)
    layers = (
        ("$mod (Alt)", "i3's keys, in every mode", ("$mod+h", "$mod+1", "$mod+Return", "$mod+Esc"), TEAL),
        ("COMMAND", "the same keys without $mod", ("h j k l", "1…0", "Return", "w S e"), BLUE),
        ("leader", "Space, or $mod+o from any mode", ("Space l", "Space t e", "Space e n", "pause: shows"), AMBER),
    )
    for i, (name, words, keys, color) in enumerate(layers):
        y = 64 + i * 74
        s.box(30, y, 760, 62, edge=color, fill=BOX, rx=10)
        s.text(50, y + 27, name, size=16, weight=700, fill=color, anchor="start")
        s.text(50, y + 47, words, size=12, fill=DIM, anchor="start")
        x = 330
        for key in keys:
            x += s.chip(x, y + 36, key, anchor="start", fill=color) + 14
    s.write("key-layers")


def plugin():
    s = Svg(820, 330, "A Rune plugin registers commands, panes, tasks and services with imux")
    s.text(410, 34, "What a plugin plugs into", size=17, weight=650)
    s.box(30, 80, 210, 190, edge=EDGE, fill="#171a20", rx=12)
    s.text(135, 108, "~/.config/imux/", size=13, fill=DIM, mono=True)
    for i, f in enumerate(("init.rn", "plugins/tasks.rn", "plugins/watch.rn")):
        s.box(50, 124 + i * 46, 170, 34, f, size=13, rx=6)
    s.arrow([(242, 175), (318, 175)], color=TEAL)
    s.text(280, 165, "loaded", size=11, fill=DIM)
    s.box(320, 120, 160, 110, "imux", "runs main() at start", edge=TEAL, size=17)
    outs = (
        ("imux::define", ":task build"),
        ("imux::pane", "a pane of widgets"),
        ("imux::task", "runs a command"),
        ("imux::on_output", "a line seen"),
        ("imux::service", "methods"),
    )
    for i, (fn, words) in enumerate(outs):
        y = 66 + i * 48
        s.arrow([(482, 175), (560, y + 17)], color=EDGE)
        s.box(562, y, 228, 36, rx=6)
        s.text(574, y + 23, fn, size=12, fill=TEAL, anchor="start", mono=True)
        s.text(778, y + 23, words, size=11, fill=DIM, anchor="end")
    s.text(410, 314, ":reload reads them again", size=12, fill=DIM)
    s.write("plugin")


def streams():
    s = Svg(820, 260, "A program reads one pane's output and writes into another")
    s.text(410, 34, "Streams: programs reading and writing panes", size=17, weight=650)
    s.box(30, 90, 190, 90, "pane 1", "make test", size=15)
    s.box(315, 90, 190, 90, "a program", "grep FAIL", edge=TEAL, size=15)
    s.box(600, 90, 190, 90, "pane 2", "what it found", size=15)
    s.arrow([(222, 135), (313, 135)], color=TEAL)
    s.text(267, 124, "output", size=11, fill=DIM)
    s.arrow([(507, 135), (598, 135)], color=TEAL)
    s.text(552, 124, "feed", size=11, fill=DIM)
    s.text(125, 215, "imux stream -p 1 output", size=11, fill=DIM, mono=True)
    s.text(695, 215, "imux stream --send -p 2 feed", size=11, fill=DIM, mono=True)
    s.text(410, 215, "imux pub / imux sub: messages", size=11, fill=DIM, mono=True)
    s.write("streams")


def overview():
    s = Svg(820, 300, "imux: a server of sessions; clients, scripts, programs and AI agents drive it")
    s.text(410, 34, "imux at a glance", size=17, weight=650)
    s.box(280, 90, 260, 130, edge=TEAL, fill="#171a20", rx=12)
    s.text(410, 118, "imux server", size=16, weight=650, fill=TEAL)
    for i, w in enumerate(("sessions · workspaces", "panes: terminals, tables,", "charts, script panes")):
        s.text(410, 146 + i * 20, w, size=12, fill=TEXT if i == 0 else DIM)
    left = (("you, in a terminal", "imux · attach"), ("shell scripts", "imux send-keys · cmd"))
    right = (("Rune scripts", "plugins · panes · tasks"), ("programs", "streams · services"), ("AI agents", "imux mcp"))
    for i, (a, b) in enumerate(left):
        y = 90 + i * 76
        s.box(30, y, 190, 54, a, b, size=14)
        s.arrow([(222, y + 27), (278, 130 + i * 50)], color=TEAL)
    for i, (a, b) in enumerate(right):
        y = 70 + i * 66
        s.box(600, y, 190, 52, a, b, size=14)
        s.arrow([(598, y + 26), (542, 115 + i * 45)], color=TEAL)
    s.text(410, 270, "everything a key does is a command any of them can run", size=12, fill=DIM)
    s.write("overview")


if __name__ == "__main__":
    for draw in (sessions, modes, splits, focus, tree, layouts, workspaces, key_layers, plugin, streams, overview):
        draw()
    # The crates' own, a file a crate (docs/diagrams/crates/NAME.py),
    # each listing its drawings in DIAGRAMS and drawing with Svg here.
    import importlib.util
    import sys

    sys.modules.setdefault("make", sys.modules[__name__])
    # The pages' own (docs/diagrams/pages/NAME.py) the same way, with
    # the shapes they share (pages/shapes.py) importable.
    sys.path.insert(0, str(OUT / "pages"))
    for folder in ("crates", "pages"):
        for path in sorted((OUT / folder).glob("*.py")):
            # One look for every diagram: colours come from the names
            # above, never a hex value of a drawing's own.
            own = re.findall(r"#[0-9a-fA-F]{6}\b", path.read_text())
            if own:
                sys.exit(f"{path.name}: colours of its own {sorted(set(own))}; use make.py's named colours")
            spec = importlib.util.spec_from_file_location(f"{folder}_{path.stem}", path)
            module = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(module)
            for draw in getattr(module, "DIAGRAMS", ()):
                draw()
    print(f"drew {len(list(OUT.glob('*.svg')))} diagrams in {OUT}")
