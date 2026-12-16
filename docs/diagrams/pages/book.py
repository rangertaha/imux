"""Diagrams for the book's sections: security, networking, extensions,
agents, the store, pane kinds and the way in."""

from make import AMBER, BLUE, DIM, EDGE, GREEN, TEAL, TEXT, Svg, RED
from shapes import group, label


def security_layers():
    s = Svg(820, 300, "A call passes four checks in turn: who is calling, the role it has, the kernel's table of what each method needs, and the feature's own leave")
    s.text(410, 34, "Every call, four checks", size=17, weight=650)
    steps = (
        ("who", "socket, manifest,\npeer key, certificate", "authentication"),
        ("role", "viewer, operator,\nadmin", "roles"),
        ("the kernel", "the least role\neach method needs", "authorization"),
        ("the feature", "folders, ports,\nopen patterns", "permissions"),
    )
    s.box(20, 96, 84, 56, "a call", "", size=14)
    for i, (name, words, page) in enumerate(steps):
        x = 128 + i * 150
        s.box(x, 76, 130, 96, "", "", edge=TEAL if i == 2 else EDGE)
        s.text(x + 65, 104, name, size=15, weight=650)
        for j, line in enumerate(words.split("\n")):
            s.text(x + 65, 128 + j * 16, line, size=11, fill=DIM)
        s.text(x + 65, 194, page, size=11, fill=TEAL, mono=True)
        s.arrow([(x - 22, 124), (x - 2, 124)], color=TEAL)
    s.box(728, 96, 72, 56, "done", "", edge=GREEN, size=14)
    s.arrow([(706, 124), (726, 124)], color=TEAL)
    s.text(764, 172, "audit log", size=11, fill=DIM)
    s.box(128, 222, 672, 40, "", "")
    s.text(144, 247, "refused at any step:", size=12, fill=RED, anchor="start", weight=600)
    s.text(274, 247, "the caller is told why, and nothing of the call has happened", size=12, fill=DIM, anchor="start")
    s.write("security-layers")


def roles_ladder():
    s = Svg(820, 330, "Four roles as steps, each allowed everything below it and more, with the callers that get each")
    s.text(410, 34, "Roles: each step allows all below it", size=17, weight=650)
    rows = (
        ("admin", "everything: the session's events, its methods, what is private", "you on the socket, imux mcp", TEAL),
        ("operator", "act: type, open and close panes, run, provide methods", "services by default", BLUE),
        ("viewer", "read: list and read panes, stream output, subscribe", "mesh peers by default", AMBER),
        ("none", "connect, and call nothing", "a mesh peer only", DIM),
    )
    for i, (name, may, who, colour) in enumerate(rows):
        indent = i * 40
        y = 62 + i * 62
        s.box(20 + indent, y, 520 - indent, 50, "", "", edge=colour)
        s.text(38 + indent, y + 22, name, size=15, weight=650, fill=colour, anchor="start")
        s.text(38 + indent, y + 40, may, size=11, fill=DIM, anchor="start")
        s.text(570, y + 30, who, size=12, fill=TEXT, anchor="start")
    s.text(570, 54, "who gets it", size=12, fill=DIM, anchor="start", weight=600)
    s.text(410, 318, "A service acting for someone with less acts with the lower of the two.", size=12, fill=DIM)
    s.write("security-roles")


def authentication_ways():
    s = Svg(820, 330, "Three ways in: the socket on this machine, a service's manifest, and a mesh peer proving its key, then known by an allow list or a certificate")
    s.text(410, 34, "Three ways in, each knows the caller", size=17, weight=650)
    s.box(310, 140, 200, 70, "the session", "gives each a role", edge=TEAL, size=16)
    group(s, 20, 60, 250, 120, "this machine")
    s.box(40, 92, 210, 70, "the socket", "owner-only folder: you, admin", size=14)
    group(s, 20, 196, 250, 110, "beside the session")
    s.box(40, 226, 210, 64, "a service", "its manifest's role", size=14)
    group(s, 550, 60, 250, 246, "another machine")
    s.box(570, 92, 210, 56, "a mesh peer", "QUIC / Noise: proves its key", size=14)
    s.box(570, 170, 100, 56, "allow list", "mesh.toml", size=12)
    s.box(680, 170, 100, 56, "certificate", "signed by a CA", size=12)
    s.box(570, 240, 210, 50, "YubiKey", "people's keys, a node's key", size=12, dash=True)
    s.arrow([(625, 148), (620, 168)])
    s.arrow([(725, 148), (730, 168)])
    s.arrow([(252, 127), (308, 160)], color=TEAL)
    s.arrow([(252, 258), (308, 192)], color=TEAL)
    s.arrow([(568, 140), (512, 168)], color=TEAL)
    s.write("security-authentication")


def file_chunks():
    s = Svg(820, 330, "A file is cut into chunks by its content, each named by its hash; the receiver lists what it lacks and only those chunks travel")
    s.text(410, 34, "imux cp: only the chunks you don't have travel", size=17, weight=650)
    group(s, 20, 58, 370, 200, "db1: sends")
    s.box(40, 88, 330, 40, "app.tar   (the tree, each file's chunk list)", "", size=12)
    colours = (EDGE, EDGE, AMBER, EDGE, AMBER, EDGE)
    for i, c in enumerate(colours):
        x = 40 + i * 56
        s.box(x, 150, 50, 40, "", "", edge=c)
        s.text(x + 25, 175, f"h{i + 1}", size=11, mono=True, fill=c if c == AMBER else DIM)
    s.text(205, 220, "FastCDC chunks, ~64 KB, named by BLAKE3", size=11, fill=DIM)
    group(s, 430, 58, 370, 200, "here: receives")
    for i, c in enumerate(colours):
        x = 450 + i * 56
        have = c != AMBER
        s.box(x, 150, 50, 40, "", "", edge=GREEN if have else AMBER, dash=not have)
        s.text(x + 25, 175, f"h{i + 1}", size=11, mono=True, fill=GREEN if have else AMBER)
    s.box(450, 88, 330, 40, "already here: the old file, a cut-short copy", "", size=12)
    s.text(615, 220, "each chunk's hash checked as it lands", size=11, fill=DIM)
    s.arrow([(372, 170), (448, 170)], color=AMBER)
    label(s, 410, 160, "h3, h5")
    s.arrow([(448, 110), (372, 110)], color=DIM, dash=True)
    label(s, 410, 100, "which?")
    s.text(410, 286, "Copied again: nothing travels. Changed in the middle: the chunks near the change.", size=12, fill=DIM)
    s.text(410, 306, "Cut short: it goes on where it stopped.", size=12, fill=DIM)
    s.write("mesh-files")


def port_forward():
    s = Svg(820, 260, "A program here connects to a local port; each connection is a stream over the mesh to the node, which connects to the service it allows")
    s.text(410, 34, "imux forward: a port here reaches a service there", size=17, weight=650)
    group(s, 20, 60, 250, 140, "here")
    s.box(40, 88, 210, 40, "psql", "", size=14)
    s.box(40, 146, 210, 40, "127.0.0.1:5432", "", size=13)
    s.arrow([(145, 128), (145, 144)])
    group(s, 550, 60, 250, 140, "db1")
    s.box(570, 92, 210, 40, "localhost:5432", "", size=13)
    s.box(570, 144, 210, 44, "the node", "checks [forward] allow", size=13, edge=TEAL)
    s.arrow([(675, 142), (675, 134)], color=TEAL)
    s.arrow([(252, 166), (568, 166)], color=TEAL, both=True)
    label(s, 410, 156, "a mesh stream per connection", size=12)
    s.text(410, 230, "-R the other way: a port on the node reaches a service here, where its [forward] listen says", size=12, fill=DIM)
    s.write("mesh-ports")


def crew():
    s = Svg(820, 330, "A lead agent opens a pane per worker; each worker publishes crew.done; a board pane prints them; the lead waits on the board and reads only the failed panes")
    s.text(410, 34, "A crew: the lead waits on one board, not every pane", size=17, weight=650)
    s.box(20, 110, 160, 70, "lead agent", "an MCP client", edge=TEAL, size=15)
    workers = ("kernel tests", "store tests", "mesh tests")
    for i, w in enumerate(workers):
        y = 64 + i * 66
        failed = i == 1
        s.box(300, y, 190, 50, w, "exit 1" if failed else "exit 0", edge=RED if failed else EDGE, size=14)
        s.arrow([(182, 145), (298, y + 25)], color=TEAL)
        s.arrow([(492, y + 25), (598, 145)], color=DIM)
    label(s, 240, 96, "open_pane")
    s.box(600, 110, 200, 70, "the board", "imux sub crew.done", size=14, edge=AMBER)
    label(s, 545, 96, "pub crew.done", mono=True)
    s.curve(700, 182, 410, 340, 100, 182, color=AMBER)
    label(s, 410, 268, "wait_for", mono=True)
    s.text(410, 312, "Then the lead reads only the pane that failed.", size=12, fill=DIM)
    s.write("agent-crews")


def extension_start():
    s = Svg(820, 250, "As a session starts it reads the config, runs init.rn, then each plugin by name, and starts the services; :reload runs the scripts again")
    s.text(410, 34, "What runs as a session starts", size=17, weight=650)
    steps = (
        ("config", "imux's defaults,\nthen yours", EDGE),
        ("init.rn", "your setup:\nkeys, layout, commands", TEAL),
        ("plugins/*.rn", "one feature each,\nby name", TEAL),
        ("services", "manifests and\nextensions switched on", BLUE),
    )
    for i, (name, words, edge) in enumerate(steps):
        x = 20 + i * 200
        s.box(x, 70, 180, 90, "", "", edge=edge)
        s.text(x + 90, 100, name, size=15, weight=650, mono=name.endswith(".rn"))
        for j, line in enumerate(words.split("\n")):
            s.text(x + 90, 126 + j * 16, line, size=11, fill=DIM)
        if i:
            s.arrow([(x - 18, 115), (x - 2, 115)], color=TEAL)
    s.curve(330, 162, 230, 220, 130, 162, color=DIM)
    s.chip(230, 206, ":reload")
    s.text(410, 238, "A script that fails says why on the command line; the session goes on.", size=12, fill=DIM)
    s.write("extensions-start")


def store_flow():
    s = Svg(820, 300, "The session's events flow into the store's SQLite file; finders, search, MCP and other sessions read it back")
    s.text(410, 34, "The store: what happened, kept and searchable", size=17, weight=650)
    sources = ("plans and agents", "panes' output", "what you typed", "notes and chat", "the mesh's audit")
    for i, src in enumerate(sources):
        y = 62 + i * 44
        s.box(20, y, 190, 34, src, "", size=12)
        s.arrow([(212, y + 17), (318, 150)], color=DIM)
    s.box(320, 110, 180, 80, "imux store", "store.sqlite3", edge=TEAL, size=16)
    readers = ("finders: / and :input", "imux search", "MCP tools", "the next session")
    for i, r in enumerate(readers):
        y = 74 + i * 50
        s.box(610, y, 190, 36, r, "", size=12)
        s.arrow([(502, 150), (608, y + 18)], color=TEAL)
    s.text(410, 286, "Kept for days you set (a month by default), in a folder only you can open.", size=12, fill=DIM)
    s.write("store-flow")


def pane_kinds():
    s = Svg(820, 230, "The kinds of pane you see most, each a small window: a terminal, the iterm, nushell, a table, a chart and the channels pane")
    s.text(410, 34, "Kinds of pane", size=17, weight=650)
    kinds = (("terminal", "$ make"), ("iterm", "blocks"), ("nu", "tables"), ("table", "rows"), ("candles", "OHLC"), ("channels", "links"))
    for i, (name, what) in enumerate(kinds):
        x = 20 + i * 132
        s.box(x, 62, 122, 110, "", "", edge=TEAL if i == 0 else EDGE)
        for j, c in enumerate((RED, AMBER, GREEN)):
            s.add(f'<circle cx="{x + 12 + j * 10}" cy="74" r="3" fill="{c}"/>')
        if name == "table":
            for r in range(4):
                s.box(x + 10, 88 + r * 18, 102, 14, "", "", rx=2)
        elif name == "candles":
            for k, (h, up) in enumerate(((30, True), (44, False), (26, True), (52, True), (36, False))):
                cx = x + 20 + k * 20
                s.add(f'<rect x="{cx - 5}" y="{150 - h}" width="10" height="{h * 0.6:.0f}" fill="{GREEN if up else RED}"/>')
        elif name == "iterm":
            s.box(x + 10, 88, 102, 24, "", "", rx=3)
            s.box(x + 10, 118, 102, 24, "", "", rx=3, edge=RED)
            s.box(x + 10, 148, 102, 16, "", "", rx=3, edge=TEAL)
        elif name == "channels":
            for k, c in enumerate((RED, GREEN, BLUE, AMBER)):
                s.add(f'<circle cx="{x + 24}" cy="{96 + k * 20}" r="5" fill="{c}"/>')
                s.box(x + 36, 89 + k * 20, 74, 14, "", "", rx=2)
        else:
            s.text(x + 14, 104, what, size=11, mono=True, fill=TEAL if i == 0 else DIM, anchor="start")
            for r in range(3):
                s.add(f'<rect x="{x + 14}" y="{116 + r * 14}" width="{60 + (r * 17) % 36}" height="4" rx="2" fill="{EDGE}"/>')
        s.text(x + 61, 196, name, size=13, weight=650, mono=True)
    s.text(410, 222, ":open NAME opens one", size=12, fill=DIM)
    s.write("pane-kinds")


def learn_path():
    s = Svg(820, 190, "Get started in order: a session, panes, layouts, workspaces, finding your way, scrolling, then your config")
    s.text(410, 34, "Get started: a few minutes each, in order", size=17, weight=650)
    steps = ("session", "panes", "layouts", "workspaces", "find", "scroll", "config")
    for i, name in enumerate(steps):
        x = 20 + i * 114
        s.box(x, 70, 100, 50, name, "", edge=TEAL if i == 0 else EDGE, size=14)
        s.text(x + 50, 142, f"{i + 1}", size=12, fill=DIM, mono=True)
        if i:
            s.arrow([(x - 12, 95), (x - 2, 95)], color=TEAL)
    s.text(410, 176, "Then the guide has the whole of each topic.", size=12, fill=DIM)
    s.write("learn-path")




def levels():
    s = Svg(820, 320, "Three levels of using imux as rising steps: Basic, then Intermediate, then Advanced, each with what it covers")
    s.text(410, 34, "Using imux: three levels", size=17, weight=650)
    steps = (
        ("Basic", "the first day", ("sessions, panes, layouts", "scrollback, the bar"), TEAL),
        ("Intermediate", "making it yours", ("config, notices, errors", "input history, pane kinds"), BLUE),
        ("Advanced", "the speed of thought", ("modes, timers, chains", "ranking, the key design"), AMBER),
    )
    for i, (name, when, what, colour) in enumerate(steps):
        x = 20 + i * 265
        top = 166 - i * 50
        s.box(x, top, 250, 284 - top, "", "", edge=colour)
        s.text(x + 18, top + 28, name, size=17, weight=650, fill=colour, anchor="start")
        s.text(x + 18, top + 48, when, size=12, fill=DIM, anchor="start")
        for j, line in enumerate(what):
            s.text(x + 18, top + 76 + j * 18, line, size=12, fill=TEXT, anchor="start")
        if i:
            s.arrow([(x - 14, top + 70), (x - 2, top + 70)], color=TEAL)
    s.text(410, 308, "Each level builds on the one before; any page can be read on its own.", size=12, fill=DIM)
    s.write("levels")


DIAGRAMS = (security_layers, roles_ladder, authentication_ways, file_chunks, port_forward,
            crew, extension_start, store_flow, pane_kinds, learn_path, levels)
