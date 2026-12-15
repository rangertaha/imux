"""imux-dag's drawings: a plan's levels, a task's states, a plan's pipes."""

from make import AMBER, BLUE, DIM, EDGE, GREEN, TEAL, Svg


def levels():
    s = Svg(820, 300, "examples/dag/demo.toml in levels: fetch; lint and build; test; ship")
    s.text(410, 34, "A plan in levels (examples/dag/demo.toml)", size=17, weight=650)
    cols = (
        ("level 1", (("fetch", 150),)),
        ("level 2", (("lint", 95), ("build", 205))),
        ("level 3", (("test", 205),)),
        ("level 4", (("ship", 150),)),
    )
    at = {}
    for i, (label, tasks) in enumerate(cols):
        x = 40 + i * 195
        s.text(x + 70, 60, label, size=12, fill=DIM)
        for name, y in tasks:
            s.box(x, y - 22, 140, 44, name, size=14, edge=TEAL if name == "build" else EDGE)
            at[name] = (x, y)
    for a, b in (("fetch", "lint"), ("fetch", "build"), ("build", "test"), ("lint", "ship"), ("test", "ship")):
        (x1, y1), (x2, y2) = at[a], at[b]
        s.arrow([(x1 + 142, y1), (x2 - 2, y2)], color=TEAL if a == "build" else DIM)
    s.text(410, 264, "imux dag --dry-run demo.toml prints these levels; parallel = 2 lets two run at once", size=12, fill=DIM)
    s.write("crate-imux-dag-levels")


def task_states():
    s = Svg(820, 300, "A task waits, may be approved, runs, may be retried, and ends done, failed or skipped")
    s.text(410, 34, "A task's states, as dag.task tells them", size=17, weight=650)
    s.box(30, 120, 130, 50, "waiting", size=14)
    s.box(200, 60, 140, 50, "approving", "approve = …", edge=AMBER, size=14)
    s.box(200, 180, 140, 50, "running", "in pane N", edge=TEAL, size=14)
    s.box(400, 180, 140, 50, "retrying", "retry = N", edge=BLUE, size=14)
    s.box(620, 60, 160, 44, "done", edge=GREEN, size=14)
    s.box(620, 125, 160, 44, "failed", edge=EDGE, size=14)
    s.box(620, 190, 160, 44, "skipped", edge=EDGE, size=14, dash=True)
    s.arrow([(162, 135), (198, 90)], color=AMBER)
    s.arrow([(162, 155), (198, 200)], color=TEAL)
    s.arrow([(270, 112), (270, 178)], color=AMBER)
    s.text(282, 150, "y", size=12, fill=AMBER, anchor="start", mono=True)
    s.arrow([(342, 78), (618, 140)], color=DIM)
    s.text(470, 96, "n: refused", size=11, fill=DIM)
    s.arrow([(342, 195), (618, 84)], color=GREEN)
    s.arrow([(342, 215), (398, 215)], color=BLUE)
    s.arrow([(470, 232), (470, 262), (270, 262), (270, 232)], color=BLUE)
    s.text(370, 280, "started again, its pipes connected again", size=11, fill=DIM)
    s.arrow([(542, 200), (618, 150)])
    s.text(700, 260, "a need failed, or the plan stopped", size=11, fill=DIM)
    s.write("crate-imux-dag-task-states")


def pipes():
    s = Svg(820, 300, "examples/dag/pipes.toml: produce's stdout into filter, filter's output printed, stderr to a file")
    s.text(410, 34, "Pipes between tasks (examples/dag/pipes.toml)", size=17, weight=650)
    s.box(40, 110, 180, 80, "produce", "a pane", size=15)
    s.box(360, 70, 180, 80, "filter", "grep 7", edge=TEAL, size=15)
    s.box(640, 70, 140, 80, "-", "imux dag's stdout", size=16)
    s.box(360, 200, 420, 56, "file:/tmp/imux-dag-warnings.log", size=13)
    s.arrow([(222, 130), (358, 110)], color=TEAL)
    s.text(290, 106, "stdout → input", size=11, fill=DIM, mono=True)
    s.text(290, 138, "eof = true", size=11, fill=DIM, mono=True)
    s.arrow([(542, 110), (638, 110)], color=TEAL)
    s.text(590, 100, "output", size=11, fill=DIM, mono=True)
    s.text(590, 132, "match line-", size=11, fill=DIM, mono=True)
    s.arrow([(222, 170), (358, 226)])
    s.text(270, 212, "stderr", size=11, fill=DIM, mono=True)
    s.text(410, 284, "tasks joined by pipes open at gates together; the gates open once every reader listens", size=12, fill=DIM)
    s.write("crate-imux-dag-pipes")


DIAGRAMS = [levels, task_states, pipes]
