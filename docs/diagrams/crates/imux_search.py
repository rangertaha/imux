"""imux-search's diagram: from a pane's text to ranked hits."""

from make import Svg, TEAL, DIM, BLUE, AMBER


def pipeline():
    s = Svg(820, 330, "A pane's text is cut into chunks, embedded and counted; a query is ranked two ways and fused")
    s.text(410, 34, "imux search: indexed every 3 s, ranked two ways", size=17, weight=650)
    # Indexing, along the top.
    steps = (
        ("pane.read", "screen + 5000 lines"),
        ("chunks", "cut where content says"),
        ("embed", "Model2Vec or hash"),
        ("kept", "vector · words · lines"),
    )
    for i, (label, sub) in enumerate(steps):
        x = 30 + i * 200
        s.box(x, 70, 160, 64, label, sub, edge=TEAL if label == "kept" else BLUE, size=14)
        if i:
            s.arrow([(x - 38, 102), (x - 2, 102)], color=BLUE)
    s.text(410, 156, "only panes that wrote since are read again; a closed pane is forgotten", size=12, fill=DIM)
    # Searching, along the bottom.
    s.box(30, 200, 160, 64, "query", "first 4 KB, 64 words", size=14)
    s.box(260, 180, 170, 46, "by meaning", "cosine of vectors", size=13)
    s.box(260, 240, 170, 46, "by the words", "BM25", size=13)
    s.box(500, 200, 140, 64, "fused", "reciprocal rank", edge=AMBER, size=14)
    s.box(690, 200, 110, 64, "hits", "best first", edge=TEAL, size=14)
    s.arrow([(192, 222), (258, 203)], color=TEAL)
    s.arrow([(192, 242), (258, 263)], color=TEAL)
    s.arrow([(432, 203), (498, 222)], color=TEAL)
    s.arrow([(432, 263), (498, 242)], color=TEAL)
    s.arrow([(642, 232), (688, 232)], color=TEAL)
    s.text(410, 312, "a chunk with none of the words is found only when near: cosine ≥ 0.25", size=12, fill=DIM)
    s.write("crate-imux-search-pipeline")


DIAGRAMS = [pipeline]
