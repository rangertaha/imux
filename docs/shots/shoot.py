"""Screenshots of imux for the docs and the README, as SVG: a real client
driven inside a detached tmux, its screen read with its colours
(`tmux capture-pane -e`) and drawn in a terminal window's frame.
Scripted, so `make shots` makes them again whenever imux changes.

    python3 docs/shots/shoot.py BIN_DIR [NAME...]

BIN_DIR holds imux and imux-dag (target/debug). Each scene writes
docs/img/NAME.svg. The panes run in a throwaway home as user `demo`:
nothing of the machine they are made on shows.
"""

import html
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time

BIN = os.path.abspath(sys.argv[1])
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
OUT = os.path.join(ROOT, "docs", "img")
COLS, ROWS = 120, 34
TMUX = ["tmux", "-L", "imux-shot"]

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


def cells(screen):
    """The screen's rows: each a list of (char, style) cells."""
    rows = []
    for line in screen.split("\n")[:ROWS]:
        style, row = {}, []
        for part in re.split(r"(\x1b\[[0-9;]*m)", line):
            match = re.fullmatch(r"\x1b\[([0-9;]*)m", part)
            if match:
                sgr(match.group(1), style)
                continue
            for char in part:
                row.append((char, dict(style)))
        rows.append(row[:COLS])
    while len(rows) < ROWS:
        rows.append([])
    return rows


def colours(style):
    fg, bg = style.get("fg", TEXT), style.get("bg")
    if style.get("reverse"):
        fg, bg = bg or GROUND, fg
    return fg, bg


def svg(name, title, screen):
    width = PAD * 2 + COLS * CELL_W
    height = BAR + PAD * 2 + ROWS * CELL_H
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
    top = BAR + PAD
    for y, row in enumerate(cells(screen)):
        base = top + y * CELL_H
        # Backgrounds first, a rect a run of one colour.
        x = 0
        while x < len(row):
            _, bg = colours(row[x][1])
            end = x
            while end < len(row) and colours(row[end][1])[1] == bg:
                end += 1
            if bg and bg != GROUND:
                out.append(f'<rect x="{PAD + x * CELL_W:.1f}" y="{base}" width="{(end - x) * CELL_W + 0.6:.1f}" '
                           f'height="{CELL_H}" fill="{bg}"/>')
            x = end
        # Then the text, a run of one style; each run placed at its cell.
        x = 0
        while x < len(row):
            style = row[x][1]
            end = x
            while end < len(row) and row[end][1] == style:
                end += 1
            text = "".join(char for char, _ in row[x:end])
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
    out.append("</g></svg>")
    with open(os.path.join(OUT, f"{name}.svg"), "w") as file:
        file.write("\n".join(out) + "\n")
    print(f"docs/img/{name}.svg")


def keys(*words, pause=0.5):
    """Keys to the client, as tmux names them (`M-Enter`, `C-c`)."""
    for word in words:
        subprocess.run([*TMUX, "send-keys", "-t", "shot", word], check=True)
        time.sleep(pause)


def type_line(text, pause=0.8):
    """A line typed into the focused terminal: INPUT (i), then back to
    COMMAND ($mod+i)."""
    keys("i", pause=0.1)
    for char in text:
        sent = r"\;" if char == ";" else char
        subprocess.run([*TMUX, "send-keys", "-t", "shot", "-l", sent], check=True)
    keys("Enter", pause=0.1)
    keys("M-i", pause=pause)      # at once: $mod+i toggles, and a pane
                                  # opened meanwhile would end INPUT itself


def screen():
    return subprocess.run([*TMUX, "capture-pane", "-p", "-e", "-t", "shot"],
                          capture_output=True, text=True).stdout


def workspace():
    """Three terminals tiled: an editor, the session's panes, a history."""
    type_line("nvim -u NONE -n -c 'syntax on' -c 'set number' examples/dag/demo.toml", 1.2)
    keys("M-Enter", pause=1.0)
    type_line("clear; imux panes", 0.6)
    type_line("ls --color=always examples examples/extensions", 0.8)
    keys("M-v", pause=1.0)        # a new terminal below
    type_line("clear; git log --graph --color=always "
              "--format='%C(yellow)%h%Creset %<(44,trunc)%s' | head -12", 1.0)


def hero():
    workspace()
    return "imux · three terminals, tiled"


def menu():
    workspace()
    keys("M-M", pause=1.0)        # the menu, on the active pane's items
    keys("Down", "Down", "Down", "Down", "Down", pause=0.3)
    return "imux · one menu: each item's command and key"


def carousel():
    """Four terminals in one row, turned into a carousel."""
    type_line("nvim -u NONE -n -c 'syntax on' -c 'set number' examples/dag/demo.toml", 1.0)
    keys("M-Enter", pause=0.8)
    type_line("clear; imux panes", 0.6)
    keys("M-Enter", pause=0.8)
    type_line("clear; git log --color=always --format='%C(yellow)%h%Creset %<(40,trunc)%s' | head -20", 0.6)
    keys("M-Enter", pause=0.8)
    type_line("clear; ls --color=always -R examples | head -24", 0.6)
    keys("M-j", pause=0.4)
    keys("`", pause=1.2)          # the carousel, COMMAND's
    # Printed again at the open card's width: a terminal keeps lines
    # wrapped at the width they were printed at.
    type_line("clear; git log --color=always --format='%C(yellow)%h%Creset %<(58,trunc)%s' | head -30", 1.0)

    return "imux · the carousel layout: the pane in front, its neighbours behind"


def command():
    workspace()
    keys(":", pause=0.4)          # COMMAND's command line
    for char in "layout ":
        subprocess.run([*TMUX, "send-keys", "-t", "shot", "-l", char], check=True)
    time.sleep(1.0)
    return "imux · COMMAND and the command line"


def dag():
    type_line("imux-dag examples/dag/demo.toml", 7.0)
    return "imux-dag · a pipeline, a pane a task"


SCENES = {"hero": hero, "menu": menu, "carousel": carousel, "command": command, "dag": dag}


def shoot(name):
    work = tempfile.mkdtemp(prefix="imux-shot-")
    shell = os.path.join(work, "shell")
    with open(shell, "w") as script:
        script.write("#!/bin/sh\nPS1='\\[\\033[1;36m\\]~/imux\\[\\033[0m\\] $ ' exec bash --norc --noprofile -i\n")
    os.chmod(shell, 0o755)
    env = dict(os.environ, IMUX_DIR=f"{work}/run", XDG_STATE_HOME=f"{work}/state",
               XDG_CONFIG_HOME=f"{work}/cfg", PATH=f"{BIN}:{os.environ['PATH']}",
               HOME=work, TERM="xterm-256color", COLORTERM="truecolor",
               SHELL=shell, USER="demo", LOGNAME="demo", GIT_PAGER="cat")
    for var in ("IMUX", "IMUX_SESSION"):
        env.pop(var, None)
    project = os.path.join(work, "imux")
    shutil.copytree(os.path.join(ROOT, "examples"), os.path.join(project, "examples"),
                    ignore=shutil.ignore_patterns("__pycache__"))
    # A history to show: the repository's own, its subjects alone.
    subprocess.run(["git", "clone", "-q", "--depth", "40", f"file://{ROOT}", os.path.join(work, "git")],
                   check=True, capture_output=True)
    shutil.move(os.path.join(work, "git", ".git"), os.path.join(project, ".git"))
    subprocess.run([*TMUX, "kill-server"], stderr=subprocess.DEVNULL)
    try:
        subprocess.run([f"{BIN}/imux", "new", "-s", "demo", "-d"], env=env, check=True, cwd=project)
        subprocess.run([*TMUX, "new-session", "-d", "-s", "shot", "-x", str(COLS), "-y", str(ROWS),
                        f"{BIN}/imux attach -t demo"], env=dict(env, SHELL="/bin/sh"), check=True,
                       cwd=project)
        subprocess.run([*TMUX, "set", "-g", "default-terminal", "tmux-256color"], check=False)
        time.sleep(1.5)
        title = SCENES[name]()
        time.sleep(0.5)
        svg(name, title, screen())
    finally:
        subprocess.run([f"{BIN}/imux", "kill", "-t", "demo"], env=env, capture_output=True)
        subprocess.run([*TMUX, "kill-server"], stderr=subprocess.DEVNULL)
        shutil.rmtree(work, ignore_errors=True)


for name in sys.argv[2:] or SCENES:
    shoot(name)
