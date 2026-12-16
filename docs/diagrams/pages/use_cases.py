"""The use cases' drawings (docs/use-cases/), one a page, U1 to U10."""

from make import AMBER, DIM, EDGE, GREEN, TEAL, TEXT, Svg, GROUP
from shapes import group, label, line


def u1_dag():
    s = Svg(820, 270, "A plan: fetch, then build, then test and lint at once, then package; build is running")
    s.text(410, 34, "A plan's tasks, each started once what it needs is done", size=17, weight=650)
    s.box(20, 116, 140, 52, "fetch", "git pull", size=14)
    s.box(200, 116, 160, 52, "build", "cargo build", edge=AMBER, size=14)
    s.box(410, 60, 160, 52, "test", "cargo test", size=14)
    s.box(410, 172, 160, 52, "lint", "cargo clippy", size=14)
    s.box(640, 116, 160, 52, "package", "", size=14)
    s.arrow([(162, 142), (198, 142)], color=TEAL)
    s.arrow([(362, 134), (408, 90)], color=TEAL)
    s.arrow([(362, 150), (408, 194)], color=TEAL)
    s.arrow([(572, 86), (638, 132)], color=TEAL)
    s.arrow([(572, 198), (638, 152)], color=TEAL)
    s.add(f'<rect x="300" y="245" width="12" height="12" rx="2" fill="none" stroke="{AMBER}" stroke-width="1.5"/>')
    s.text(318, 255, "running now: the plan's pane shows each task's state as it goes", size=12, fill=DIM, anchor="start")
    s.write("use-case-u1-dag")


def u2_streams():
    s = Svg(820, 300, "make test's stdout goes through grep to the screen, its stderr to errors.log; both started together at a gate")
    s.text(410, 34, "Two tasks piped: stdout one way, stderr another", size=17, weight=650)
    group(s, 20, 54, 480, 130, "started together, at a gate", edge=TEAL)
    s.box(40, 96, 180, 56, "produce", "make test", size=14)
    s.box(300, 96, 180, 56, "filter", "grep -i fail", size=14)
    s.box(40, 222, 180, 52, "errors.log", "a file", edge=AMBER, size=14)
    s.box(600, 96, 190, 56, "printed", "on the screen", edge=GREEN, size=14)
    s.arrow([(222, 124), (298, 124)], color=TEAL)
    label(s, 260, 116, "stdout", mono=True)
    s.arrow([(130, 154), (130, 220)], color=TEAL)
    label(s, 168, 194, "stderr", mono=True)
    s.arrow([(482, 124), (598, 124)], color=TEAL)
    label(s, 545, 116, "lines with FAIL")
    s.write("use-case-u2-streams")


def u3_fleet():
    s = Svg(820, 380, "Your session reaches machines through imux fleet (ssh, kubectl, docker, the mesh); :mesh shows mesh nodes by tag")
    s.text(410, 34, "One session, every kind of machine", size=17, weight=650)
    s.box(300, 56, 220, 48, "your session", "", edge=TEAL, size=15)
    s.box(185, 156, 220, 52, "imux fleet", "nodes, by tag", size=14)
    s.box(540, 156, 240, 52, ":mesh", "nodes grouped by tag", size=14)
    s.arrow([(370, 106), (310, 154)], color=TEAL)
    s.arrow([(460, 106), (640, 154)], color=TEAL)
    nodes = (("web1", "a server", "ssh"), ("prod/api-0", "a pod", "kubectl exec"), ("dev-db", "a container", "docker exec"))
    for i, (name, kind, how) in enumerate(nodes):
        x = 20 + i * 190
        s.box(x, 290, 170, 52, name, kind, size=14)
        start = 235 + i * 60
        s.arrow([(start, 210), (x + 85, 288)], color=TEAL)
        label(s, (start + x + 85) / 2, 254, how, mono=True)
    s.box(610, 290, 190, 52, "laptop", "a mesh node", edge=AMBER, size=14)
    s.arrow([(407, 196), (640, 288)], color=TEAL)
    label(s, 540, 238, "imux mesh run", mono=True)
    s.arrow([(705, 210), (725, 288)], color=DIM, dash=True)
    label(s, 730, 252, "open: its panes", anchor="start")
    s.write("use-case-u3-fleet")


def u4_agents():
    lanes = (("You", 100), ("Claude", 300), ("imux agents", 510), ("a pane: an agent CLI", 710))
    steps = (
        (0, 1, "refactor the parser, test it", False),
        (1, 2, "spawn_agent(prompt, worktree)", False),
        (2, 3, "claude \"…\" in its own git worktree", False),
        (3, 2, "waiting: \"Do you want to…\"", True),
        (2, 1, "list_agents: waiting", True),
        (1, 2, "answer_agent(\"1\")", False),
        (3, 2, "done", True),
        (1, 2, "agent_result: output, diff", False),
    )
    top, gap = 92, 40
    bottom = top + 30 + len(steps) * gap
    s = Svg(820, bottom + 84, "Claude, through imux mcp, starts an agent in a pane, answers its question and reads its result")
    s.text(410, 34, "An agent driven by another, in a pane you watch", size=17, weight=650)
    for name, x in lanes:
        s.box(x - 85, 52, 170, 38, name, "", edge=TEAL if name == "You" else EDGE, size=13)
        line(s, [(x, top), (x, bottom)])
    for n, (a, b, words, answer) in enumerate(steps):
        y = top + 34 + n * gap
        xa, xb = lanes[a][1], lanes[b][1]
        tip = -4 if xb > xa else 4
        s.arrow([(xa, y), (xb + tip, y)], color=DIM if answer else TEAL, dash=answer)
        s.text((xa + xb) / 2, y - 7, words, size=11, fill=DIM if answer else TEXT, mono=True)
    s.box(40, bottom + 14, 740, 40, "", "", fill=GROUP, size=12)
    s.text(410, bottom + 39, "every agent is a pane you watch; some questions only you may answer", size=12, fill=DIM)
    s.write("use-case-u4-agents")


def u5_fleet_run():
    s = Svg(820, 270, "One command on every web node, a pane each; the bar sums them up: 3 of 3 ok")
    s.text(410, 34, "A command on every node of a tag", size=17, weight=650)
    s.box(20, 110, 240, 52, "", "", size=13)
    s.text(140, 141, ":fleet run tag:web uptime", size=12, mono=True, fill=TEAL)
    for i, node in enumerate(("web1", "web2", "web3")):
        y = 52 + i * 68
        s.box(340, y, 160, 48, node, "uptime", size=14, edge=GREEN)
        s.arrow([(262, 136), (338, y + 24)], color=TEAL)
        s.arrow([(502, y + 24), (578, 136)], color=TEAL)
    s.box(580, 110, 220, 52, "", "", size=14)
    s.text(690, 131, "the bar", size=14, weight=600)
    s.text(690, 151, "fleet run: 3/3 ok", size=11, mono=True, fill=GREEN)
    s.text(410, 256, "a pane a node, as cards, each command waiting at a gate until all are open", size=12, fill=DIM)
    s.write("use-case-u5-fleet-run")


def u6_logs():
    s = Svg(820, 370, "Two log panes filtered into one; a message said on the mesh reaches every node's bar, signed")
    s.text(410, 34, "Logs gathered here, a word sent everywhere", size=17, weight=650)
    group(s, 20, 54, 520, 152, "your session", edge=TEAL)
    s.box(40, 84, 190, 46, "api logs", "a pane", size=13)
    s.box(40, 144, 190, 46, "worker logs", "a pane", size=13)
    s.box(330, 112, 190, 50, "filter", "grep ERROR", size=14)
    s.arrow([(232, 107), (328, 130)], color=TEAL)
    s.arrow([(232, 167), (328, 146)], color=TEAL)
    label(s, 280, 104, "output")
    s.box(40, 266, 200, 54, "you", "mesh.say", size=14, edge=TEAL)
    s.box(460, 236, 200, 48, "web1", "its bar shows it", size=14)
    s.box(460, 302, 200, 48, "web2", "its bar shows it", size=14)
    s.arrow([(242, 290), (458, 260)], color=TEAL)
    s.arrow([(242, 296), (458, 326)], color=TEAL)
    label(s, 350, 268, "signed gossip")
    s.write("use-case-u6-logs-and-messages")


def u7_approval():
    s = Svg(820, 300, "A deploy plan waits at a gate for a person: y deploys production, n stops what needs it")
    s.text(410, 34, "A plan that waits for a person", size=17, weight=650)
    for i, (name, sub) in enumerate((("build", ""), ("deploy canary", ""), ("smoke test", ""))):
        x = 20 + i * 150
        s.box(x, 70, 130, 50, name, sub, size=13)
        if i:
            s.arrow([(x - 18, 95), (x - 2, 95)], color=TEAL)
    s.box(480, 66, 320, 58, "Deploy to production? y/n", "", edge=AMBER, size=14)
    s.arrow([(432, 95), (478, 95)], color=TEAL)
    s.box(470, 210, 150, 52, "deploy production", "", edge=GREEN, size=13)
    s.box(650, 210, 150, 52, "stopped", "what needs it: skipped", size=13)
    s.arrow([(600, 126), (545, 208)], color=TEAL)
    label(s, 562, 166, "y", mono=True, size=13)
    s.arrow([(680, 126), (725, 208)], color=TEAL)
    label(s, 712, 166, "n", mono=True, size=13)
    s.text(20, 240, "the gate is a pane: the question, and", size=12, fill=DIM, anchor="start")
    s.text(20, 258, "a notice on the bar until it is answered", size=12, fill=DIM, anchor="start")
    s.write("use-case-u7-approval")


def u8_sources():
    s = Svg(820, 320, "Nodes found from ~/.ssh/config, kubectl, docker or any program become the fleet; it opens panes, decks, plans and agents")
    s.text(410, 34, "Where the fleet's nodes come from", size=17, weight=650)
    sources = (
        ("~/.ssh/config", True),
        ("kubectl get pods -l app=api", True),
        ("docker ps", True),
        ("any program: JSON lines (EC2…)", False),
    )
    for i, (words, mono) in enumerate(sources):
        y = 58 + i * 62
        s.box(20, y, 270, 46, size=13)
        s.text(155, y + 28, words, size=12 if mono else 13, mono=mono)
        s.arrow([(292, y + 23), (358, 164)], color=TEAL)
    s.box(360, 134, 170, 60, "imux fleet", "its nodes, by tag", edge=TEAL, size=15)
    s.box(590, 134, 210, 60, "panes and decks", "plans · agents", size=14)
    s.arrow([(532, 164), (588, 164)], color=TEAL)
    s.write("use-case-u8-sources")


def u9_agents_far():
    s = Svg(820, 440, "An orchestrating agent starts agents here, on web1 and on a laptop over the mesh; a plan runs tasks on build servers; all are panes you watch")
    s.text(410, 34, "Agents on many machines, all in panes", size=17, weight=650)
    s.box(40, 56, 300, 52, "an orchestrating agent", "imux mcp", edge=TEAL, size=14)
    s.box(40, 156, 300, 52, "imux agents", "here", size=14)
    s.box(500, 156, 290, 52, "imux dag plan", "tasks with node =", size=14)
    s.arrow([(190, 110), (190, 154)], color=TEAL)
    s.box(20, 276, 240, 56, "an agent CLI on web1", "in a pane", size=13)
    s.box(290, 276, 240, 56, "an agent CLI on laptop", "over the mesh", size=13)
    s.box(560, 276, 240, 56, "tasks on build servers", "a pane each", size=13)
    s.arrow([(140, 210), (140, 274)], color=TEAL)
    label(s, 140, 246, "agent.spawn {node: web1}", mono=True)
    s.arrow([(260, 210), (400, 274)], color=TEAL)
    label(s, 380, 236, "agent.spawn {node: laptop}", mono=True)
    s.arrow([(645, 210), (680, 274)], color=TEAL)
    s.box(310, 384, 200, 44, "you", "", edge=TEAL, size=15)
    for x in (140, 410, 680):
        s.arrow([(x, 334), (410 + (x - 410) * 0.25, 382)], color=DIM, dash=True)
    label(s, 600, 368, "every one a pane you watch")
    s.write("use-case-u9-agents-across-machines")


def u10_remote():
    s = Svg(820, 290, "From your machine: imux cp copies db1's logs here; imux forward makes localhost:5432 reach postgres on db1")
    s.text(410, 34, "A remote machine's files and services, used from here", size=17, weight=650)
    group(s, 20, 56, 240, 200, "your machine", edge=TEAL)
    group(s, 560, 56, 240, 200, "db1, a mesh node")
    s.box(36, 86, 208, 56, "your editor and tools", "", size=13)
    s.box(36, 176, 208, 56, "", "", size=13)
    s.text(140, 209, "localhost:5432", size=13, mono=True)
    s.box(576, 86, 208, 56, "", "", size=13)
    s.text(680, 119, "/srv/app/logs/", size=13, mono=True)
    s.box(576, 176, 208, 56, "postgres", "on its own localhost", size=13)
    s.arrow([(246, 114), (574, 114)], color=TEAL, both=True)
    label(s, 410, 106, "imux cp db1:/srv/app/logs .", mono=True)
    s.arrow([(246, 204), (574, 204)], color=TEAL)
    label(s, 410, 196, "imux forward db1:5432", mono=True)
    s.text(410, 278, "over the mesh: each node's roles allow it, and its audit log keeps it", size=12, fill=DIM)
    s.write("use-case-u10-remote-dev")


DIAGRAMS = (u1_dag, u2_streams, u3_fleet, u4_agents, u5_fleet_run, u6_logs, u7_approval, u8_sources, u9_agents_far, u10_remote)
