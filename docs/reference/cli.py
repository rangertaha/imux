"""Writes docs/reference/cli.md from imux's own help: every command of the
`imux` program, grouped, with its usage and options.

    python3 docs/reference/cli.py [path/to/imux]     (make cli-reference)
"""

import re
import subprocess
import sys
from pathlib import Path

IMUX = sys.argv[1] if len(sys.argv) > 1 else "target/debug/imux"
OUT = Path(__file__).with_name("cli.md")

GROUPS = (
    ("Sessions", "Start, attach, list and end sessions.",
     ("new", "tutor", "attach", "list", "kill", "forget", "rename", "views", "backup", "restore", "state", "server")),
    ("Panes", "Drive a session's panes from a shell or a script, as tmux's commands do.",
     ("open", "popup", "panes", "pane", "send-keys", "capture", "run", "keys", "reload", "trigger")),
    ("Programs and services", "Read and write panes' streams, join the kernel, publish and subscribe.",
     ("stream", "streams", "service", "services", "call", "api", "ext", "publish", "subscribe", "channel")),
    ("Signals", "Tell the session and the person how things are going.",
     ("notify", "progress", "fdc3")),
    ("History", "Find what happened and what you typed.",
     ("history", "search", "store", "notes-export")),
    ("Automation and agents", "Plans of tasks, agent CLIs, and the MCP server.",
     ("dag", "agents", "mcp")),
    ("Networking", "Other machines: the mesh, files, ports and the fleet.",
     ("mesh", "cloud", "cp", "forward", "fleet")),
)


def help_of(*words):
    done = subprocess.run([IMUX, *words, "--help"], capture_output=True, text=True, check=False)
    return done.stdout.strip()


def commands_in(text):
    m = re.search(r"^Commands:\n(.*?)(?:\n\n|\Z)", text, re.S | re.M)
    if not m:
        return []
    return [line.split()[0] for line in m.group(1).splitlines()
            if re.match(r"^  [a-z]", line) and line.split()[0] != "help"]


def section(words, depth):
    text = help_of(*words)
    about = text.split("\n\n", 1)[0].replace("\n", " ")
    rest = text.split("\n\n", 1)[1] if "\n\n" in text else ""
    out = [f"{'#' * depth} `imux {' '.join(words)}`", "", about, "", "```text", rest, "```", ""]
    for sub in commands_in(text):
        out += section((*words, sub), depth + 1)
    return out


def main():
    top = help_of()
    every = commands_in(top)
    grouped = {c for _, _, cs in GROUPS for c in cs}
    missing = [c for c in every if c not in grouped]
    if missing:
        sys.exit(f"commands in no group: {missing}; add them to GROUPS in {__file__}")
    lines = [
        "# The imux program",
        "",
        "Every command of the `imux` program, grouped by what it is for, each with",
        "its usage and options as `imux COMMAND --help` prints them. The commands",
        "typed after `:` inside imux are in [commands](commands.md).",
        "",
        "<!-- Made from imux's own help: make cli-reference -->",
        "",
        "| group | commands |",
        "|---|---|",
    ]
    for name, _, cs in GROUPS:
        anchor = name.lower().replace(" ", "-")
        links = ", ".join(f"`{c}`" for c in cs if c in every)
        lines.append(f"| [{name}](#{anchor}) | {links} |")
    lines.append("")
    for name, what, cs in GROUPS:
        lines += [f"## {name}", "", what, ""]
        for c in cs:
            if c in every:
                lines += section((c,), 3)
    OUT.write_text("\n".join(lines).rstrip() + "\n")
    print(OUT)


main()
