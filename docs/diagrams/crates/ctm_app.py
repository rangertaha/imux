"""ctm-app's diagrams: where the runner sits, and its loop."""

from make import Svg, TEAL, DIM, AMBER, BLUE, EDGE


def parts():
    s = Svg(820, 300, "main builds an Application holding a ctm Manager and hands it to ctm_app::run")
    s.text(410, 34, "An application on ctm-app", size=17, weight=650)
    s.box(30, 90, 170, 110, edge=EDGE, fill="#171a20", rx=10)
    s.text(115, 116, "fn main()", size=14, weight=650, mono=True)
    for i, line in enumerate(("Manager::new(..)", "manager.command(..)", "ctm_app::run(&mut app)")):
        s.text(115, 142 + i * 20, line, size=11, fill=DIM, mono=True)
    s.arrow([(202, 145), (278, 145)], color=TEAL)
    s.box(280, 70, 260, 150, edge=TEAL, fill="#171a20", rx=12)
    s.text(410, 96, "impl Application", size=14, weight=650, fill=TEAL, mono=True)
    s.box(300, 112, 220, 40, "ctm::Manager", "panes, keys, the bar", size=13)
    s.box(300, 164, 220, 40, "Components", "what a pane can open", size=13)
    s.arrow([(542, 145), (618, 145)], color=TEAL)
    s.box(620, 70, 170, 150, edge=AMBER, fill="#171a20", rx=10)
    s.text(705, 96, "ctm_app::run", size=14, weight=650, fill=AMBER, mono=True)
    for i, line in enumerate(("the terminal set up", "the loop", "OSC 52 copies", "signals, panics", "the terminal put back")):
        s.text(705, 122 + i * 19, line, size=11, fill=DIM)
    s.box(280, 240, 260, 40, "ctm_data::waker::Waker", "background work wakes the loop", edge=BLUE, size=12, dash=True)
    s.arrow([(410, 238), (410, 222)], color=BLUE)
    s.write("crate-ctm-app-parts")


def loop():
    s = Svg(820, 360, "run draws when something changed, then sleeps until a key, woken work, a frame, the minute or the slow look")
    s.text(410, 34, "The loop inside run()", size=17, weight=650)
    s.box(320, 66, 180, 44, "draw, if changed", "manager.view(frame)", edge=TEAL, size=13)
    s.box(560, 140, 230, 44, "take_clipboard · take_browse", "OSC 52 · the browser", size=12)
    s.box(320, 214, 180, 44, "sleep", "until something wakes it", size=13)
    s.box(40, 140, 230, 44, "event() · tick()", "Flow::Exit ends it", size=13)
    s.arrow([(502, 88), (640, 138)], color=TEAL)
    s.arrow([(640, 186), (502, 236)], color=TEAL)
    s.arrow([(318, 236), (160, 186)], color=TEAL)
    s.arrow([(160, 138), (318, 88)], color=TEAL)
    wakes = (
        ("a key, the mouse, a paste", "the terminal's reader thread"),
        ("Waker::wake()", "background work landed"),
        ("16 ms", "while something animates"),
        ("the clock's minute", "minute(\"HH:MM\")"),
        ("250 ms", "the slow look"),
    )
    for i, (what, why) in enumerate(wakes):
        y = 286 + (i // 3) * 34
        x = 40 + (i % 3) * 260
        s.text(x, y, what, size=12, fill=AMBER, anchor="start", mono=True)
        s.text(x, y + 15, why, size=11, fill=DIM, anchor="start")
    s.write("crate-ctm-app-loop")


DIAGRAMS = [parts, loop]
