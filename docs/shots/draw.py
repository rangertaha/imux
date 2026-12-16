"""How the docs draw a terminal's screen as SVG, for the screenshots
(`shots/shoot.py`) and the recordings (`casts/svg.py`) alike: a screen as
tmux's `capture-pane -e` gives it, its colours read, drawn in a terminal
window's frame. A recording's frames are played by one CSS animation, so
it plays wherever an SVG shows, GitHub's README too.
"""
import html
import re

# The window: a cell's size, the frame's colours.
CELL_W, CELL_H, FONT = 8.6, 18, 14.2
PAD, BAR = 18, 34
GROUND, TEXT = "#0b0f14", "#c9d1d9"
FRAME = "#161b22"

# xterm's 16 colours, as a dark theme draws them.
BASIC = ["#1b1f24", "#ff7b72", "#3fb950", "#d29922", "#58a6ff", "#bc8cff", "#39c5cf", "#b1bac4",
         "#6e7681", "#ffa198", "#56d364", "#e3b341", "#79c0ff", "#d2a8ff", "#56d4dd", "#ffffff"]


def xterm256(n):
    if n < 16:
        return BASIC[n]
    if n < 232:
        n -= 16
        steps = [0, 95, 135, 175, 215, 255]
        return "#%02x%02x%02x" % (steps[n // 36], steps[(n // 6) % 6], steps[n % 6])
    grey = 8 + (n - 232) * 10
    return "#%02x%02x%02x" % (grey, grey, grey)


def sgr(params, style):
    """Applies an SGR sequence's parameters to `style`."""
    codes = [int(p) if p.isdigit() else 0 for p in params.split(";")] if params else [0]
    i = 0
    while i < len(codes):
        c = codes[i]
        if c == 0:
            style.clear()
        elif c == 1:
            style["bold"] = True
        elif c == 2:
            style["dim"] = True
        elif c == 3:
            style["italic"] = True
        elif c == 4:
            style["underline"] = True
        elif c == 7:
            style["reverse"] = True
        elif c == 22:
            style.pop("bold", None)
            style.pop("dim", None)
        elif c == 23:
            style.pop("italic", None)
        elif c == 24:
            style.pop("underline", None)
        elif c == 27:
            style.pop("reverse", None)
        elif 30 <= c <= 37:
            style["fg"] = BASIC[c - 30]
        elif 90 <= c <= 97:
            style["fg"] = BASIC[c - 90 + 8]
        elif 40 <= c <= 47:
            style["bg"] = BASIC[c - 40]
        elif 100 <= c <= 107:
            style["bg"] = BASIC[c - 100 + 8]
        elif c == 39:
            style.pop("fg", None)
        elif c == 49:
            style.pop("bg", None)
        elif c == 59:
            style.pop("ul", None)
        elif c in (38, 48, 58) and i + 1 < len(codes):
            # 58: the underline's colour (the focused pane's edge the next
            # split opens at), its numbers never read as codes of their own.
            key = {38: "fg", 48: "bg", 58: "ul"}[c]
            if codes[i + 1] == 5 and i + 2 < len(codes):
                style[key] = xterm256(codes[i + 2])
                i += 2
            elif codes[i + 1] == 2 and i + 4 < len(codes):
                style[key] = "#%02x%02x%02x" % tuple(codes[i + 2:i + 5])
                i += 4
        i += 1



def cells(screen, cols, rows):
    """The screen's rows: each a list of (char, style) cells."""
    # tmux's capture carries a style over from one line's end to the
    # next line's start without saying it again: kept from row to row.
    out, style = [], {}
    for line in screen.split("\n")[:rows]:
        row = []
        for part in re.split(r"(\x1b\[[0-9;]*m)", line):
            match = re.fullmatch(r"\x1b\[([0-9;]*)m", part)
            if match:
                sgr(match.group(1), style)
                continue
            for char in part:
                row.append((char, dict(style)))
        out.append(row[:cols])
    while len(out) < rows:
        out.append([])
    return out


def colours(style):
    fg, bg = style.get("fg", TEXT), style.get("bg")
    if style.get("reverse"):
        fg, bg = bg or GROUND, fg
    return fg, bg


def size(cols, rows):
    """The window's width and height."""
    return PAD * 2 + cols * CELL_W, BAR + PAD * 2 + rows * CELL_H


def window(cols, rows, title):
    """The window's frame, its title bar and the opening of its text."""
    width, height = size(cols, rows)
    out = [f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width:.0f} {height:.0f}" '
           f'width="{width:.0f}" height="{height:.0f}" role="img" aria-label="{html.escape(title)}">',
           '<defs><filter id="shadow" x="-5%" y="-5%" width="110%" height="115%">'
           '<feDropShadow dx="0" dy="8" stdDeviation="10" flood-opacity="0.45"/></filter></defs>',
           f'<rect x="4" y="4" width="{width - 8:.0f}" height="{height - 12:.0f}" rx="12" '
           f'fill="{GROUND}" filter="url(#shadow)"/>',
           f'<path d="M4 16 a12 12 0 0 1 12 -12 h{width - 32:.0f} a12 12 0 0 1 12 12 v{BAR - 12} '
           f'h-{width - 8:.0f} z" fill="{FRAME}"/>']
    for n, colour in enumerate(["#ff5f57", "#febc2e", "#28c840"]):
        out.append(f'<circle cx="{26 + n * 20}" cy="{4 + BAR / 2:.0f}" r="6" fill="{colour}"/>')
    out.append(f'<text x="{width / 2:.0f}" y="{4 + BAR / 2 + 5:.0f}" text-anchor="middle" '
               f'font-family="ui-sans-serif, system-ui, sans-serif" font-size="13" fill="#8b949e">'
               f'{html.escape(title)}</text>')
    out.append(f'<g font-family="\'JetBrains Mono\', \'Fira Code\', ui-monospace, SFMono-Regular, '
               f'Menlo, Consolas, monospace" font-size="{FONT}" xml:space="preserve">')
    return out


def row(cells_of_row, base):
    """A row's elements, its top at `base`."""
    out = []
    # Backgrounds first, a rect a run of one colour.
    x = 0
    while x < len(cells_of_row):
        _, bg = colours(cells_of_row[x][1])
        end = x
        while end < len(cells_of_row) and colours(cells_of_row[end][1])[1] == bg:
            end += 1
        if bg and bg != GROUND:
            out.append(f'<rect x="{PAD + x * CELL_W:.1f}" y="{base}" width="{(end - x) * CELL_W + 0.6:.1f}" '
                       f'height="{CELL_H}" fill="{bg}"/>')
        x = end
    # Then the text, a run of one style; each run placed at its cell.
    x = 0
    while x < len(cells_of_row):
        style = cells_of_row[x][1]
        end = x
        while end < len(cells_of_row) and cells_of_row[end][1] == style:
            end += 1
        text = "".join(char for char, _ in cells_of_row[x:end])
        fg, _ = colours(style)
        extra = []
        if style.get("bold"):
            extra.append('font-weight="bold"')
        if style.get("dim"):
            extra.append('opacity="0.6"')
        if style.get("italic"):
            extra.append('font-style="italic"')
        if style.get("underline") and not style.get("ul"):
            extra.append('text-decoration="underline"')
        if style.get("underline") and style.get("ul"):
            # An underline of its own colour: a line under the run.
            out.append(f'<rect x="{PAD + x * CELL_W:.1f}" y="{base + CELL_H - 2}" '
                       f'width="{(end - x) * CELL_W:.1f}" height="1.2" fill="{style["ul"]}"/>')
        # Each word at its own cell: a font a little off the grid never
        # drifts along a line.
        for word in re.finditer(r"\S+", text):
            at = x + word.start()
            attrs = [f'x="{PAD + at * CELL_W:.1f}"', f'y="{base + CELL_H - 5}"', f'fill="{fg}"',
                     f'textLength="{len(word.group()) * CELL_W:.1f}"', 'lengthAdjust="spacing"', *extra]
            out.append(f'<text {" ".join(attrs)}>{html.escape(word.group())}</text>')
        x = end
    return out


def still(title, screen, cols, rows):
    """A screen, drawn."""
    out = window(cols, rows, title)
    top = BAR + PAD
    for y, cells_of_row in enumerate(cells(screen, cols, rows)):
        out.extend(row(cells_of_row, top + y * CELL_H))
    out.append("</g></svg>")
    return "\n".join(out) + "\n"


def played(title, frames, cols, rows, hold=3.0):
    """Frames (each a time in seconds and a screen), drawn as one SVG that
    plays them, round and round, `hold` seconds on the last. Each row
    drawn once, however many frames show it."""
    out = window(cols, rows, title)
    width, height = size(cols, rows)
    top = BAR + PAD
    rows_seen, defs, shown = {}, [], []
    for _, screen in frames:
        ids = []
        for cells_of_row in cells(screen, cols, rows):
            body = "".join(row(cells_of_row, 0))
            if body not in rows_seen:
                rows_seen[body] = f"r{len(rows_seen)}"
                defs.append(f'<g id="{rows_seen[body]}">{body}</g>')
            ids.append(rows_seen[body])
        shown.append(ids)
    total = frames[-1][0] + hold
    # The frames stacked, one screen apart; one animation moves the stack
    # a screen at a time, each frame held until the next one's time.
    step = rows * CELL_H
    keyframes = []
    for n, (at, _) in enumerate(frames):
        keyframes.append(f"{100 * at / total:.3f}%{{transform:translateY({-n * step:.0f}px)}}")
    out.append(f'<defs>{"".join(defs)}<clipPath id="screen"><rect x="0" y="{top}" '
               f'width="{width:.0f}" height="{step}"/></clipPath></defs>')
    out.append(f'<style>@keyframes play{{{"".join(keyframes)}}}'
               f'.frames{{animation:play {total:.2f}s step-end infinite}}</style>')
    out.append('<g clip-path="url(#screen)"><g class="frames">')
    for n, ids in enumerate(shown):
        for y, rid in enumerate(ids):
            out.append(f'<use href="#{rid}" y="{top + n * step + y * CELL_H}"/>')
    out.append("</g></g></g></svg>")
    return "\n".join(out) + "\n"
