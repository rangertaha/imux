"""The recordings as animated SVGs: each docs/casts/NAME.cast (every
frame a whole screen, as record.py writes them) drawn as
docs/casts/NAME.svg, frame by frame as the screenshots are drawn
(shots/draw.py), played by CSS wherever the SVG shows.

    python3 docs/casts/svg.py [NAME...]

record.py runs it after each recording.
"""
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(os.path.dirname(HERE), "shots"))
import draw  # noqa: E402

CLEAR = "\x1b[H\x1b[2J"


def convert(name):
    with open(os.path.join(HERE, f"{name}.cast")) as cast:
        header = json.loads(cast.readline())
        frames = []
        for line in cast:
            at, kind, text = json.loads(line)
            if kind != "o":
                continue
            frames.append((at, text.removeprefix(CLEAR).replace("\r\n", "\n")))
    title = header.get("title", f"imux: {name}")
    svg = draw.played(title, frames, header["width"], header["height"])
    with open(os.path.join(HERE, f"{name}.svg"), "w") as out:
        out.write(svg)
    print(f"docs/casts/{name}.svg: {len(frames)} frames, {len(svg) // 1024} KiB")


def main():
    names = sys.argv[1:] or sorted(
        name[:-5] for name in os.listdir(HERE) if name.endswith(".cast"))
    for name in names:
        convert(name)


if __name__ == "__main__":
    main()
