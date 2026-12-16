"""What the pages' diagrams share beyond make.py: a group drawn around
boxes, a line with no tip, and a label set on an arrow."""

from make import BG, DIM, EDGE, TEAL, GROUP


def group(s, x, y, w, h, title, edge=EDGE):
    """A dashed frame around boxes that belong together, its title in its
    top-left corner."""
    s.box(x, y, w, h, edge=edge, fill=GROUP, rx=12, dash=True)
    s.text(x + 14, y + 20, title, size=12, fill=TEAL if edge == TEAL else DIM, weight=600, anchor="start")


def line(s, points, color=EDGE):
    """A plain line: two parts that belong together, no direction."""
    path = " ".join(f"{'M' if i == 0 else 'L'}{x},{y}" for i, (x, y) in enumerate(points))
    s.add(f'<path d="{path}" fill="none" stroke="{color}" stroke-width="1.6"/>')


def label(s, x, y, words, mono=False, size=11, anchor="middle"):
    """Words on an arrow, on a patch of the card so the line stops under
    them."""
    width = len(words) * (6.7 if mono else 6.2) * size / 11 + 8
    left = {"middle": x - width / 2, "start": x - 4, "end": x - width + 4}[anchor]
    s.add(f'<rect x="{left}" y="{y - size}" width="{width}" height="{size + 6}" rx="3" fill="{BG}"/>')
    s.text(x, y, words, size=size, fill=DIM, mono=mono, anchor=anchor)
