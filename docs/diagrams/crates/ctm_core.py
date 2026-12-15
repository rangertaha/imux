"""ctm-core's diagrams: its modules, the tree, how keys are read, and
how a config is layered."""

from make import Svg, TEAL, DIM, AMBER, BLUE, GREEN, EDGE


def modules():
    s = Svg(820, 380, "ctm-core's modules by what they are about; ctm re-exports them")
    s.text(410, 34, "ctm-core: pure state, no terminal", size=17, weight=650)
    groups = (
        ("the tree", ("tree", "ops · moves", "floating · scope", "note"), TEAL),
        ("commands", ("command", "duration"), BLUE),
        ("keys", ("keys", "keymap", "line"), BLUE),
        ("the config", ("config", "include"), AMBER),
        ("what you do", ("model · hmm", "operator", "usage"), GREEN),
        ("timing", ("trace",), DIM),
    )
    for i, (name, mods, color) in enumerate(groups):
        x = 30 + i * 128
        s.box(x, 66, 120, 196, edge=color, fill="#171a20", rx=10)
        s.text(x + 60, 90, name, size=13, weight=650, fill=color)
        for j, mod in enumerate(mods):
            s.box(x + 10, 104 + j * 38, 100, 30, rx=6)
            s.text(x + 60, 124 + j * 38, mod, size=12, mono=True)
    s.box(250, 300, 320, 50, "ctm", "re-exports them; adds the screen", edge=TEAL, size=15)
    s.arrow([(410, 266), (410, 298)], color=TEAL)
    s.text(410, 372, "std, serde and slotmap only: every change of state is a function", size=12, fill=DIM)
    s.write("crate-ctm-core-modules")


def tree():
    s = Svg(820, 360, "A Tree: workspaces, each a root container; containers hold nodes; leaves hold panes; floats sit beside")
    s.text(410, 34, "Tree: one arena of nodes, keyed by NodeId", size=17, weight=650)
    nodes = {
        "ws": (210, 80, "Workspace 1", "root · floating", TEAL),
        "root": (210, 150, "Container", "layout: SplitH", EDGE),
        "a": (100, 230, "Kind::Pane", "PaneId 1", EDGE),
        "c": (320, 230, "Container", "layout: TabbedH", EDGE),
        "b": (240, 310, "Kind::Pane", "PaneId 2", EDGE),
        "d": (400, 310, "Kind::Pane", "PaneId 3", EDGE),
    }
    for a, b in (("ws", "root"), ("root", "a"), ("root", "c"), ("c", "b"), ("c", "d")):
        (x1, y1, *_), (x2, y2, *_) = nodes[a], nodes[b]
        s.arrow([(x1, y1 + 20), (x2, y2 - 20)])
    for x, y, label, sub, edge in nodes.values():
        s.box(x - 70, y - 20, 140, 40, label, sub, edge=edge, size=12, rx=8)
    s.box(500, 70, 290, 120, edge=AMBER, fill="#171a20", rx=10)
    s.text(645, 94, "the floating layer", size=13, weight=650, fill=AMBER)
    s.box(515, 110, 260, 62, "Float", "pane · x y w h in hundredths · back", size=12)
    s.box(500, 215, 290, 115, edge=EDGE, fill="#171a20", rx=10)
    s.text(645, 240, "what the Tree keeps", size=13, weight=650)
    for i, line in enumerate(("current, previous workspace", "each container's focused child", "focus history · locked panes", "check(): the invariants hold")):
        s.text(645, 264 + i * 18, line, size=12, fill=DIM)
    s.write("crate-ctm-core-tree")


def reader():
    s = Svg(820, 300, "A Reader turns chords into Steps: a count, an operator, a motion, an Act")
    s.text(410, 34, "Keys in, a Step out: Reader::feed", size=17, weight=650)
    keys = ("2", "d", "3", "w")
    steps = ("Pending", "Pending", "Pending", "Act")
    for i, (key, step) in enumerate(zip(keys, steps)):
        x = 80 + i * 110
        s.chip(x, 90, key)
        s.arrow([(x, 100), (x, 136)], color=TEAL if step == "Act" else DIM)
        s.box(x - 48, 140, 96, 34, step, edge=TEAL if step == "Act" else EDGE, size=12, rx=6)
    s.text(55, 70, "chords", size=11, fill=DIM, anchor="start")
    s.box(500, 80, 290, 110, edge=TEAL, fill="#171a20", rx=10)
    s.text(645, 104, "Act", size=14, weight=650, fill=TEAL)
    for i, line in enumerate(('action: "hide"', "count: Some(2)", 'motion: column-right, Some(3)', "text: None")):
        s.text(520, 128 + i * 16, line, size=12, fill=DIM, anchor="start", mono=True)
    s.arrow([(472, 157), (498, 140)], color=TEAL)
    s.text(410, 226, "Other steps: Unbound(keys) · Typed(text) · Cancelled (Esc)", size=12, fill=DIM, mono=True)
    s.text(410, 250, "the mode (a ModeMap) says which keys are motions, operators and acts,", size=12, fill=DIM)
    s.text(410, 268, "and whether it takes counts and text", size=12, fill=DIM)
    s.write("crate-ctm-core-reader")


def layers():
    s = Svg(820, 250, "A Config is read in layers: modes.config, default.config, yours, the os blocks, lines added at run time")
    s.text(410, 34, "A config, read in layers: a later line wins for its key", size=17, weight=650)
    layers = (
        ("modes.config", "BUILT_IN_CONFIG", DIM),
        ("default.config", "DEFAULT_CONFIG", DIM),
        ("your config", "Config::extend", TEAL),
        ("os NAME { }", "its system's, last", AMBER),
        ("added lines", "Config::extend_lines", BLUE),
    )
    for i, (name, sub, color) in enumerate(layers):
        x = 30 + i * 156
        s.box(x, 70, 140, 64, name, sub, edge=color, size=13)
        if i:
            s.arrow([(x - 14, 102), (x - 2, 102)], color=TEAL)
    s.text(185, 162, "Config::default()", size=12, fill=DIM, mono=True)
    s.add(f'<line x1="30" y1="148" x2="326" y2="148" stroke="{EDGE}" stroke-width="1.5"/>')
    s.text(410, 200, "an error names its line; nothing of that text is taken", size=12, fill=DIM)
    s.text(410, 222, "include FILE puts a file's lines in its place first (include::expand)", size=12, fill=DIM)
    s.write("crate-ctm-core-layers")


DIAGRAMS = [modules, tree, reader, layers]
