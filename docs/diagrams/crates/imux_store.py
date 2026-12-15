"""imux-store's diagrams: what it hears, what it keeps, what it answers."""

from make import Svg, TEAL, DIM, BLUE, AMBER


def flow():
    s = Svg(820, 420, "The store hears the session's events and panes' output, keeps them in SQLite, and answers calls")
    s.text(410, 34, "imux store: heard, kept, asked", size=17, weight=650)
    # What comes in.
    s.box(20, 70, 200, 130, edge=BLUE, fill="#171a20")
    s.text(120, 94, "events it subscribes to", size=13, weight=600)
    for i, topic in enumerate(("dag.* · agent.* · fleet.*", "pane.* · client.*", "input.history · chat.say", "note.* · metrics.sample", "perf.spans · mesh.*")):
        s.text(120, 118 + i * 17, topic, size=11, fill=DIM, mono=True)
    s.box(20, 220, 200, 70, "watched panes' output", "imux stream · Plain", size=13)
    s.arrow([(222, 135), (298, 170)], color=BLUE)
    s.arrow([(222, 255), (298, 215)], color=BLUE)
    # The store.
    s.box(300, 140, 160, 100, "imux store", "a service: store", edge=TEAL, size=15)
    # The database.
    s.box(540, 60, 260, 340, edge=TEAL, fill="#171a20", rx=12)
    s.text(670, 84, "store.sqlite3", size=14, weight=650, fill=TEAL, mono=True)
    groups = (
        ("history", "event · metric · span"),
        ("output", "archive"),
        ("plans", "dag_run · dag_task"),
        ("", "dag_need · dag_pipe"),
        ("person", "note · typed · chat"),
        ("", "fdc3_channel"),
        ("graph", "perf_node · perf_call"),
        ("mesh", "mesh_config · mesh_trust"),
        ("", "mesh_peer · mesh_door"),
        ("", "mesh_key"),
    )
    for i, (group, tables) in enumerate(groups):
        y = 112 + i * 26
        if group:
            s.text(560, y, group, size=11, fill=AMBER, anchor="start")
        s.text(620, y, tables, size=11, fill=DIM, anchor="start", mono=True)
    s.arrow([(462, 175), (538, 175)], color=TEAL)
    s.text(500, 166, "write", size=11, fill=TEAL)
    s.arrow([(538, 215), (462, 215)])
    s.text(500, 232, "read", size=11, fill=DIM)
    # What goes out.
    s.box(300, 290, 160, 70, "calls answered", "store.* · perf.*", size=13)
    s.arrow([(380, 242), (380, 288)], color=TEAL)
    s.text(120, 330, "one connection, one task:", size=11, fill=DIM)
    s.text(120, 346, "writes queued, reads after them", size=11, fill=DIM)
    s.write("crate-imux-store-flow")


DIAGRAMS = [flow]
