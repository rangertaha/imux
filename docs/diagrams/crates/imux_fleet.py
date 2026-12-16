"""imux-fleet's diagrams: where its nodes come from and how each is
reached; a run across nodes."""

from make import Svg, EDGE, TEAL, DIM, BLUE, AMBER, GREEN, GROUP


def reach():
    s = Svg(820, 420, "The inventory and the sources give named, tagged nodes; each is reached by ssh, kubectl, docker or imux mesh run")
    s.text(410, 34, "Nodes: written, found, reached", size=17, weight=650)
    s.box(20, 64, 220, 70, "fleet.toml [node.NAME]", "written: options allowed", size=13, edge=TEAL)
    sources = (
        ("[source.ssh]", "Host lines of ~/.ssh/config"),
        ("[source.kube.NAME]", "running pods: NAME/POD"),
        ("[source.docker]", "running containers: docker/NAME"),
        ("[source.command.NAME]", "a program's JSON lines"),
    )
    for i, (name, sub) in enumerate(sources):
        y = 150 + i * 54
        s.box(20, y, 220, 44, name, sub, size=12, edge=BLUE)
        s.arrow([(242, y + 22), (318, 210)], color=BLUE)
    s.arrow([(242, 99), (318, 180)], color=TEAL)
    s.box(320, 140, 180, 110, edge=TEAL, fill=GROUP)
    s.text(410, 166, "the fleet", size=15, weight=650, fill=TEAL)
    s.text(410, 188, "names, each one way", size=11, fill=DIM)
    s.text(410, 206, "and its tags", size=11, fill=DIM)
    s.text(410, 230, "tag:web+prod · all", size=11, fill=AMBER, mono=True)
    ways = (
        ("ssh", "ssh -t [options] -- HOST LINE"),
        ("kube", "kubectl exec -it POD -- sh -c LINE"),
        ("docker", "docker exec -it [options] NAME sh -c"),
        ("mesh", "imux mesh run [--tty] PEER -- sh -c"),
    )
    for i, (way, words) in enumerate(ways):
        y = 70 + i * 66
        s.box(580, y, 220, 52, way, words, size=13)
        s.arrow([(502, 195), (578, y + 26)], color=TEAL)
    s.text(410, 384, "a source's line is data: no options, no unknown keys, no name starting with -", size=12, fill=DIM)
    s.text(410, 404, "a name the inventory writes wins over one a source finds", size=12, fill=DIM)
    s.write("crate-imux-fleet-reach")


def run():
    s = Svg(820, 330, "fleet.run: every node's pane opens at its gate; once all are open the gates open; exit codes summed")
    s.text(410, 34, "fleet.run: open all, then start all", size=17, weight=650)
    steps = (
        ("select", "names · tag: · all", TEAL),
        ("open at gates", "a held pane a node, as cards", TEAL),
        ("open the gates", "only once every pane is open", TEAL),
        ("results", "ok · failed · killed", GREEN),
    )
    for i, (name, sub, color) in enumerate(steps):
        x = 30 + i * 196
        s.box(x, 80, 170, 70, name, sub, size=14, edge=color)
        if i < 3:
            s.arrow([(x + 172, 115), (x + 194, 115)], color=TEAL)
    s.box(226, 190, 170, 60, "a pane will not open", "the rest closed: nothing ran", size=12, edge=AMBER, dash=True)
    s.arrow([(311, 152), (311, 188)], color=AMBER)
    s.box(618, 190, 170, 60, "fleet.run.done", "published · bar: 3/3 ok", size=13, edge=EDGE)
    s.arrow([(703, 152), (703, 188)])
    s.text(410, 290, "fleet.result {\"run\": \"run-…\"} gives each node's pane, state, exit code; seconds from start to the last end", size=12, fill=DIM)
    s.write("crate-imux-fleet-run")


DIAGRAMS = [reach, run]
