"""imux-agents' drawings: who drives the agents, and an agent's states."""

from make import AMBER, BLUE, DIM, EDGE, GREEN, TEAL, TEXT, Svg, pane, screen


def flow():
    s = Svg(820, 340, "Callers reach the agents extension; it opens each agent in a pane and a worktree")
    s.text(410, 34, "Who drives the agents, and where they run", size=17, weight=650)
    callers = (
        ("imux mcp", "spawn_agent · agent_result"),
        (":agent PROMPT", "the command line"),
        ("imux call", "agent.spawn · agent.list"),
    )
    for i, (a, b) in enumerate(callers):
        y = 70 + i * 78
        s.box(30, y, 190, 56, a, b, size=14)
        s.arrow([(222, y + 28), (296, 175)], color=TEAL)
    s.box(298, 120, 200, 110, "imux agents", "watches every 0.5 s", edge=TEAL, size=16)
    s.text(398, 250, "bar: agents: 2 working, 1 NEED YOU", size=11, fill=DIM, mono=True)
    screen(s, 560, 60, 230, 230, "session")
    pane(s, 572, 86, 206, 60, "agent claude-1", sub="working")
    pane(s, 572, 154, 206, 60, "agent claude-2", focused=True, sub="needs-person")
    pane(s, 572, 222, 206, 56, "agent codex-3", sub="done")
    s.arrow([(500, 160), (570, 116)], color=TEAL)
    s.arrow([(500, 175), (570, 184)], color=TEAL)
    s.arrow([(500, 190), (570, 250)], color=TEAL)
    s.text(410, 300, "each pane: branch imux/agent/NAME in its own git worktree", size=12, fill=DIM)
    s.text(410, 322, "$XDG_STATE_HOME/imux/worktrees/REPO/NAME", size=11, fill=DIM, mono=True)
    s.write("crate-imux-agents-flow")


def states():
    s = Svg(820, 330, "An agent works, waits for an answer or a person, and ends done or failed")
    s.text(410, 34, "What an agent's screen says of it", size=17, weight=650)
    s.box(320, 70, 180, 56, "working", "writing, or thinking", edge=TEAL, size=15)
    s.box(60, 180, 190, 56, "waiting", "an answer may be given", edge=BLUE, size=15)
    s.box(570, 180, 190, 56, "needs-person", "only you answer", edge=AMBER, size=15)
    s.box(250, 260, 140, 50, "done", "exit 0", edge=GREEN, size=14)
    s.box(430, 260, 140, 50, "failed", "exit not 0, budget", edge=EDGE, size=14)
    s.arrow([(330, 128), (200, 178)], color=TEAL)
    s.text(96, 150, "quiet 1.5 s at a prompt", size=11, fill=DIM, anchor="start")
    s.arrow([(490, 128), (620, 178)], color=TEAL)
    s.text(604, 146, "an escalate phrase on screen", size=11, fill=DIM, anchor="start")
    s.arrow([(80, 178), (80, 98), (318, 98)], dash=True)
    s.text(90, 90, "[[auto]] answer, or agent.answer", size=11, fill=DIM, anchor="start")
    s.arrow([(380, 128), (330, 258)])
    s.arrow([(440, 128), (490, 258)])
    s.text(410, 200, "its program ends", size=11, fill=TEXT)
    s.write("crate-imux-agents-states")


DIAGRAMS = [flow, states]
