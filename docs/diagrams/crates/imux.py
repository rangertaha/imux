"""The imux crate's drawings: a session and what reaches it, its kinds of
pane, and its command line by group."""

from make import AMBER, BLUE, DIM, EDGE, GREEN, TEAL, TEXT, Svg, screen, GROUP


def session():
    s = Svg(860, 420, "A session's server, what connects to its socket, and the services its kernel routes")
    s.text(430, 34, "A session: one server, one socket, everything else connects", size=17, weight=650)
    # The server.
    s.box(300, 70, 260, 280, edge=TEAL, fill=GROUP, rx=12)
    s.text(430, 96, "imux server -s work", size=14, weight=650, fill=TEAL, mono=True)
    s.text(430, 114, "work.sock", size=11, fill=DIM, mono=True)
    for i, (label, sub) in enumerate(
        (
            ("views", "each client's workspaces, focus"),
            ("panes", "one pool: terminals, tables, chat"),
            ("kernel", "topics and methods"),
            ("scripts", "init.rn, plugins/*.rn"),
        )
    ):
        s.box(320, 128 + i * 52, 220, 42, label, sub, size=13, rx=6)
    # Clients on the left.
    left = (
        ("imux attach", "a terminal, drawn"),
        ("imux run · send-keys", "one request, answered"),
        ("imux stream · sub", "bytes or JSON lines"),
        ("imux mcp", "an agent's tools"),
    )
    for i, (a, b) in enumerate(left):
        y = 80 + i * 66
        s.box(30, y, 200, 50, a, b, size=13)
        s.arrow([(232, y + 25), (298, 150 + i * 52)], color=TEAL)
    # Services on the right.
    right = (
        ("imux mesh · store · fleet", "imux's own, a process each"),
        ("imux dag · agents · search", "each off until switched on"),
        ("exec-service NAME CMD", "a program of yours"),
        ("imux::service", "a Rune plugin's, in process"),
    )
    for i, (a, b) in enumerate(right):
        y = 80 + i * 66
        s.box(630, y, 200, 50, a, b, size=12)
        s.arrow([(628, y + 25), (563, 212 + i * 26)], color=EDGE)
    # The saved layout under it.
    s.arrow([(430, 352), (430, 376)], color=DIM, dash=True)
    s.text(430, 396, "$XDG_STATE_HOME/imux/work.json: the layout, saved as it changes", size=12, fill=DIM, mono=True)
    s.write("crate-imux-session")


def panes():
    s = Svg(860, 360, "imux's kinds of pane: those opened from the picker, and those a source fills")
    s.text(430, 34, "Kinds of pane", size=17, weight=650)
    s.text(215, 66, ":open KIND, the picker, pane.open", size=12, fill=DIM, mono=True)
    s.text(645, 66, "pane.open only: a source fills them", size=12, fill=DIM, mono=True)
    opened = (
        ("terminal", "a program in a pty", TEAL),
        ("iterm", "a terminal, a box below", TEAL),
        ("nu", "lines run by nu --mcp", TEXT),
        ("chat", "chat.say, chat.presence", TEXT),
        ("channels", "FDC3 channels, intents", TEXT),
        ("a script's", "imux::pane(#{..})", AMBER),
    )
    for i, (name, sub, colour) in enumerate(opened):
        col, row = i % 2, i // 2
        x, y = 30 + col * 195, 82 + row * 78
        s.box(x, y, 180, 62, rx=6)
        s.text(x + 90, y + 27, name, size=14, weight=600, fill=colour, mono=True)
        s.text(x + 90, y + 47, sub, size=11, fill=DIM)
    fed = (
        ("feed", "terminal output"),
        ("table", "schema, rows, actions"),
        ("candles", "bars"),
        ("ladder", "depth"),
    )
    for i, (name, sub) in enumerate(fed):
        col, row = i % 2, i // 2
        x, y = 460 + col * 195, 82 + row * 78
        s.box(x, y, 180, 62, rx=6)
        s.text(x + 90, y + 27, name, size=14, weight=600, fill=BLUE, mono=True)
        s.text(x + 90, y + 47, sub, size=11, fill=DIM)
    s.box(460, 250, 375, 64, rx=6, dash=True)
    s.text(647, 274, "imux stream --send -p N feed", size=12, fill=TEAL, mono=True)
    s.text(647, 296, "imux stream -p N events: keys, picks, size", size=12, fill=DIM, mono=True)
    s.text(430, 342, "an iterm is a terminal shown another way: $mod+Shift+i switches", size=12, fill=DIM)
    s.write("crate-imux-panes")


def commands():
    s = Svg(860, 400, "imux's subcommands, by what they are for")
    s.text(430, 34, "The command line, by group", size=17, weight=650)
    groups = (
        ("sessions", ("new", "attach", "ls", "kill", "forget", "rename", "server"), TEAL),
        ("driving panes", ("send-keys", "capture", "run", "open", "popup", "pane", "panes", "trigger"), TEAL),
        ("the session", ("views", "keys", "reload", "notify", "progress", "history"), GREEN),
        ("programs", ("stream", "streams", "pub", "sub", "channel", "fdc3"), BLUE),
        ("services", ("services", "call", "api", "service", "ext", "mcp"), BLUE),
        ("imux's own", ("mesh", "store", "fleet", "dag", "agents", "search"), AMBER),
    )
    for i, (title, words, colour) in enumerate(groups):
        col, row = i % 3, i // 3
        x, y = 30 + col * 273, 64 + row * 160
        s.box(x, y, 255, 145, rx=8)
        s.text(x + 14, y + 24, title, size=14, weight=650, fill=colour, anchor="start")
        for j, word in enumerate(words):
            wx = x + 14 + (j % 2) * 118
            wy = y + 50 + (j // 2) * 24
            s.text(wx, wy, word, size=12, fill=TEXT, anchor="start", mono=True)
    s.text(430, 390, "-t SESSION names the session; -p N a pane", size=12, fill=DIM)
    s.write("crate-imux-commands")


DIAGRAMS = [session, panes, commands]
