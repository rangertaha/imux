"""docs/architecture.md's drawings: the whole of imux, and whose role a
call carries."""

from make import AMBER, DIM, TEAL, Svg
from shapes import group, label, line


def overview():
    s = Svg(880, 470, "Clients reach a session's tiling and kernel; the extensions sit around the kernel; the mesh reaches other machines")
    s.text(440, 34, "imux: clients, a session, its extensions", size=17, weight=650)
    group(s, 20, 54, 220, 300, "Clients")
    clients = (
        ("a terminal", "imux attach"),
        ("another terminal", "imux attach"),
        ("programs", "imux call · imux stream"),
        ("an AI agent", "imux mcp"),
    )
    for i, (a, b) in enumerate(clients):
        s.box(34, 80 + i * 66, 192, 52, a, b, size=14)
    group(s, 270, 54, 290, 400, "A session: imux server", edge=TEAL)
    s.box(290, 80, 250, 52, "tiling tree", "i3tui", size=14)
    s.box(290, 168, 250, 52, "terminal panes", "PTY + vt100", size=14)
    s.box(290, 256, 250, 52, "pane streams", "bytes in and out", size=14)
    s.box(290, 368, 250, 56, "kernel", "every method, every role", edge=TEAL, size=15)
    line(s, [(415, 132), (415, 168)])
    line(s, [(415, 220), (415, 256)])
    # Terminals draw the tiling; programs and agents call the kernel.
    s.arrow([(228, 106), (288, 106)], color=TEAL)
    s.arrow([(228, 172), (288, 112)], color=TEAL)
    s.arrow([(228, 238), (288, 282)], color=TEAL)
    s.arrow([(228, 244), (288, 384)], color=TEAL)
    s.arrow([(228, 304), (288, 396)], color=TEAL)
    group(s, 590, 54, 270, 340, "Extensions, part of imux")
    extensions = (
        ("imux dag", "plans"),
        ("imux agents", "agent CLIs"),
        ("imux fleet", "ssh · kube · docker"),
        ("imux store", "SQLite"),
        ("imux search", "by meaning"),
        ("imux mesh", "WireGuard"),
    )
    for i, (a, b) in enumerate(extensions):
        y = 76 + i * 51
        s.box(606, y, 238, 42, size=13)
        s.text(620, y + 26, a, size=13, weight=600, anchor="start")
        s.text(830, y + 26, b, size=11, fill=DIM, anchor="end")
        s.arrow([(542, 396), (604, y + 21)], color=DIM, both=True, width=1.2)
    s.box(606, 412, 238, 42, "other machines' sessions", edge=AMBER, size=13, dash=True)
    s.arrow([(725, 374), (725, 410)], color=DIM, dash=True, both=True)
    label(s, 768, 397, "WireGuard", size=10)
    s.write("architecture-overview")


def roles():
    s = Svg(820, 470, "A mesh peer's or an extension's call reaches the kernel with a role; the kernel refuses what that role may not")
    s.text(410, 34, "Every call carries a role, and the kernel checks it", size=17, weight=650)
    s.box(40, 64, 240, 52, "a mesh peer", "its role: mesh.toml or its certificate", size=14)
    s.box(40, 188, 240, 56, "imux mesh", "an extension, admin", size=14)
    s.box(540, 188, 240, 56, "an extension", "its manifest's role", size=14)
    s.box(320, 300, 180, 56, "kernel", "", edge=TEAL, size=16)
    s.box(40, 400, 330, 52, "the session's methods", "", size=14)
    s.box(450, 400, 330, 52, "other extensions' methods", "told the caller's role", size=14)
    s.arrow([(160, 118), (160, 186)], color=TEAL)
    label(s, 172, 158, "the peer's role", anchor="start")
    s.arrow([(200, 246), (330, 298)], color=TEAL)
    label(s, 200, 282, "at most the peer's role")
    s.arrow([(620, 246), (490, 298)], color=TEAL)
    label(s, 620, 282, "its manifest's role")
    s.arrow([(370, 358), (240, 398)], color=TEAL)
    label(s, 250, 376, "refuses what the role may not")
    s.arrow([(450, 358), (580, 398)], color=TEAL)
    s.write("architecture-roles")


DIAGRAMS = (overview, roles)
