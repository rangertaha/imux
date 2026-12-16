"""docs/fdc3.md's drawings: a context broadcast on a channel, and an
intent raised to the one pane that handles it."""

from make import AMBER, DIM, EDGE, GREEN, TEAL, TEXT, Svg
from shapes import group, label

RED = "#ff5f57"


def channels():
    s = Svg(820, 300, "A quote picked in one table is broadcast on the red channel; every other pane on red is told it and turns to it")
    s.text(410, 34, "Channels: panes on one channel hear each other's contexts", size=17, weight=650)
    group(s, 20, 54, 780, 170, "the red channel", edge=EDGE)
    s.add(f'<rect x="20" y="54" width="6" height="170" rx="3" fill="{RED}"/>')
    s.box(44, 92, 200, 60, "quotes", "a table: Enter on AAPL", edge=RED, size=14)
    s.box(560, 80, 220, 48, "order book", "turns to AAPL", edge=RED, size=14)
    s.box(560, 150, 220, 48, "chart", "turns to AAPL", edge=RED, size=14)
    s.box(310, 92, 180, 60, "the session", "FDC3's desktop agent", edge=TEAL, size=14)
    s.arrow([(246, 122), (308, 122)], color=TEAL)
    label(s, 277, 112, "broadcast")
    s.arrow([(492, 114), (558, 104)], color=TEAL)
    s.arrow([(492, 130), (558, 174)], color=TEAL)
    s.box(44, 246, 360, 38, "", "", size=12)
    s.text(224, 270, '{"type": "fdc3.instrument", "id": {"ticker": "AAPL"}}', size=11, mono=True, fill=AMBER)
    s.text(420, 270, "the context: a JSON object with a type; a pane joining later", size=12, fill=DIM, anchor="start")
    s.text(420, 288, "is told the channel's newest one", size=12, fill=DIM, anchor="start")
    s.write("fdc3-channels")


def intents():
    s = Svg(820, 330, "A row's Chart action raises ViewChart; the session finds the one handler that takes it (or asks which, or starts one) and tells it; its result comes back")
    s.text(410, 34, "Intents: ask for something done, whoever does it", size=17, weight=650)
    s.box(20, 70, 180, 60, "quotes", "a row's action: Chart", size=14)
    s.box(320, 70, 190, 60, "the session", "finds the handler", edge=TEAL, size=14)
    s.box(600, 60, 200, 48, "order book", "takes ViewChart", edge=GREEN, size=14)
    s.box(600, 126, 200, 48, "chart-cli", "started for it", edge=EDGE, size=14, dash=True)
    s.arrow([(202, 100), (318, 100)], color=TEAL)
    label(s, 260, 90, "raise ViewChart", mono=True)
    s.arrow([(512, 92), (598, 84)], color=TEAL)
    label(s, 555, 78, "intent")
    s.arrow([(512, 110), (598, 150)], color=DIM, dash=True)
    s.arrow([(600, 100), (514, 108)], color=DIM, dash=True)
    rows = (
        ("one handler takes it", "it is told the intent; the raiser hears raised", TEXT),
        ("several take it", "a chooser asks you which", TEXT),
        ("none takes it", "an intent block in the config starts one", TEXT),
    )
    for i, (a, b, c) in enumerate(rows):
        y = 214 + i * 34
        s.text(40, y, a, size=13, weight=600, anchor="start", fill=c)
        s.text(250, y, b, size=12, fill=DIM, anchor="start")
    s.text(600, 214, "the handler's result", size=12, fill=DIM, anchor="start")
    s.text(600, 232, "goes back to the raiser", size=12, fill=DIM, anchor="start")
    s.write("fdc3-intents")


DIAGRAMS = (channels, intents)
