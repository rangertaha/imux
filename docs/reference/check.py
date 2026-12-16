"""Checks the book against the imux program: every `imux ...` line in a
code block, and every `imux ...` in inline code, names a command the
program has, with flags it takes. Exits 1 on any that does not.

    python3 docs/reference/check.py [path/to/imux]     (make docs-check)
"""

import functools
import glob
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
IMUX = sys.argv[1] if len(sys.argv) > 1 else str(ROOT / "target/debug/imux")

@functools.lru_cache(None)
def help_of(path):
    r = subprocess.run([IMUX, *path, "--help"], capture_output=True, text=True)
    return r.stdout if r.returncode == 0 else None

def subs(text):
    m = re.search(r"^Commands:\n(.*?)(?:\n\n|\Z)", text, re.S | re.M)
    out = set()
    if m:
        for line in m.group(1).splitlines():
            if re.match(r"^  [a-z]", line):
                out.add(line.split()[0])
        for a in re.findall(r"\[aliases?: ([^\]]+)\]", m.group(1)):
            out.update(x.strip() for x in a.split(","))
    return out

def flags(text):
    return set(re.findall(r"(--[a-z][a-z0-9-]*)", text)) | set(re.findall(r"(?<![\w-])(-[a-zA-Z])\b", text))

GLOBAL = {"-t", "--target", "-h", "--help", "-V", "--version"}
bad = []


def check_line(f, n, line):
    """One `imux ...` command line, `imux ` left out."""
    # Quoted words are a command's arguments, not its flags.
    bare = re.sub(r"'[^']*'|\"[^\"]*\"|\$\([^)]*\)", "ARG", line)
    words, _, after = (" " + bare + " ").partition(" -- ")
    if after.strip().startswith("imux "):
        check_line(f, n, after.strip()[5:])
    words = words.split()
    where = f"{Path(f).relative_to(ROOT)}:{n}"
    path = []
    text = help_of(())
    for w in words:
        if w.startswith("-") or not re.match(r"^[a-z][a-z0-9-]*$", w):
            break
        if not subs(text):
            break
        if w not in subs(text) and help_of(tuple(path + [w])) is None:
            bad.append(f"{where}: unknown command `imux {' '.join(path + [w])}`")
            return
        path.append(w)
        text = help_of(tuple(path)) or ""
    if not path:
        return
    known = flags(text) | GLOBAL
    for w in words[len(path):]:
        w = w.split("=")[0]
        if re.match(r"^--?[a-zA-Z][\w-]*$", w) and w not in known:
            bad.append(f"{where}: `imux {' '.join(path)}` has no {w}")


for f in sorted(glob.glob(str(ROOT / "docs/**/*.md"), recursive=True)) + [str(ROOT / "README.md")]:
    # The keys tables are made from the code; the program reference is
    # the help itself; Nushell's `imux ...` are the plugin's commands.
    if "/crates/keys/" in f or f.endswith(("reference/cli.md", "nushell.md", "imux-nu.md")):
        continue
    fence = False
    for n, line in enumerate(open(f), 1):
        if line.lstrip().startswith("```"):
            fence = not fence
            continue
        pat = r"^\s*(?:\$\s*)?imux ((?:[a-z][a-z0-9-]*)(?: [^`#|;&]*)?)" if fence else r"`imux ((?:[a-z][a-z0-9-]*)(?: [^`#|;&]*)?)`"
        for m in re.finditer(pat, line):
            check_line(f, n, m.group(1))
for line in sorted(set(bad)):
    print(line)
sys.exit(1 if bad else 0)
