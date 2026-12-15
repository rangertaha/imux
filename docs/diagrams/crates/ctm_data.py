"""ctm-data's diagrams: a feed's way from a source to a pane, and its
pace."""

from make import Svg, TEAL, DIM, AMBER, BLUE, EDGE


def feed():
    s = Svg(820, 340, "A Feed reads and follows a Source on tokio, keeps the Rows, and a pane takes what changed")
    s.text(410, 34, "A source, its feed, and the pane that shows it", size=17, weight=650)
    s.box(30, 80, 190, 110, edge=BLUE, fill="#171a20", rx=10)
    s.text(125, 104, "impl Source", size=14, weight=650, fill=BLUE, mono=True)
    s.text(125, 132, "read() → Vec<Record>", size=12, fill=DIM, mono=True)
    s.text(125, 154, "follow() → Changes", size=12, fill=DIM, mono=True)
    s.text(125, 174, "(none: read again)", size=11, fill=DIM)
    s.box(300, 70, 220, 200, edge=TEAL, fill="#171a20", rx=12)
    s.text(410, 96, "Feed (a tokio task)", size=14, weight=650, fill=TEAL)
    s.box(320, 112, 180, 40, "Rows", "merge · apply", size=13)
    s.box(320, 164, 180, 40, "Status", "Loading · Live · Failed", size=13)
    s.box(320, 216, 180, 40, "Pace", "Focused · Shown · Unseen", size=13)
    s.arrow([(222, 120), (298, 120)], color=TEAL)
    s.text(260, 110, "Change", size=11, fill=DIM)
    s.box(600, 80, 190, 110, edge=EDGE, fill="#171a20", rx=10)
    s.text(695, 104, "the pane", size=14, weight=650)
    s.text(695, 132, "feed.rows()", size=12, fill=DIM, mono=True)
    s.text(695, 152, "feed.take_applied()", size=12, fill=DIM, mono=True)
    s.text(695, 172, "feed.status()", size=12, fill=DIM, mono=True)
    s.arrow([(522, 130), (598, 130)], color=TEAL)
    s.text(560, 120, "Applied", size=11, fill=DIM)
    s.arrow([(598, 236), (522, 236)], color=AMBER)
    s.text(660, 232, "feed.seen(focused)", size=12, fill=AMBER, mono=True)
    s.text(660, 250, "feed.refresh()", size=12, fill=AMBER, mono=True)
    s.text(410, 310, "a Waker, when the application has one, wakes its loop to draw what landed", size=12, fill=DIM)
    s.write("crate-ctm-data-feed")


def pace():
    s = Svg(820, 260, "A feed that cannot follow reads again every 5 s focused, 15 s shown, 10 s after a failure, and not at all unseen")
    s.text(410, 34, "Every: how often a feed reads again", size=17, weight=650)
    rows = (
        ("Seen::Focused", "every.focused", "5 s", TEAL),
        ("Seen::Shown", "every.shown", "15 s", BLUE),
        ("a failed read", "every.failed", "10 s", AMBER),
        ("Seen::Unseen", "parked", "until drawn again", DIM),
    )
    for i, (seen, field, wait, color) in enumerate(rows):
        y = 70 + i * 40
        s.box(40, y, 200, 30, rx=6, edge=color)
        s.text(140, y + 20, seen, size=12, fill=color, mono=True)
        s.arrow([(244, y + 15), (300, y + 15)], color=color)
        s.text(310, y + 20, field, size=12, fill=DIM, anchor="start", mono=True)
        s.text(470, y + 20, wait, size=13, anchor="start")
    s.text(410, 244, "Pace::take() says the most the pane was seen since the feed last asked", size=12, fill=DIM)
    s.write("crate-ctm-data-pace")


DIAGRAMS = [feed, pace]
