"""Checks the book against imux itself, and exits 1 on what does not match:

- every `imux ...` line in a code block, and every `imux ...` in inline
  code, names a command the program has, with flags it takes;
- every `imux::NAME` a page or an example uses is a function the Rune
  module registers;
- every leader sequence a page names (`Space f i`) is bound by the
  default configs, and every `$mod+KEY` too;
- every kind of pane imux opens is on the pane-kinds page;
- every `imux call METHOD PARAMS` gives its parameters as JSON;
- every crate names a README crates.io can show, not a page of the book;
- every link from the README and the other files outside the book to a
  page of it, and to a heading there, leads somewhere;
- a page's "Next:" is a link;
- every config example (a block with `bindsym`, `leader`, `set $mod`...)
  starts a session, every plan example passes `imux dag --dry-run`, and
  every Rune example with a `pub fn main` (or none at all, run as one)
  loads as a session's init.rn without an error: each in a throwaway session
  of its own, in a temporary folder.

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
    # The program reference is the help itself; Nushell's `imux ...` are
    # the plugin's commands.
    if f.endswith(("reference/cli.md", "nushell.md", "imux-nu.md")):
        continue
    fence = False
    for n, line in enumerate(open(f), 1):
        if line.lstrip().startswith("```"):
            fence = not fence
            continue
        pat = r"^\s*(?:\$\s*)?imux ((?:[a-z][a-z0-9-]*)(?: [^`#|;&]*)?)" if fence else r"`imux ((?:[a-z][a-z0-9-]*)(?: [^`#|;&]*)?)`"
        for m in re.finditer(pat, line):
            check_line(f, n, m.group(1))

def pages():
    return sorted(glob.glob(str(ROOT / "docs/**/*.md"), recursive=True)) + [str(ROOT / "README.md")]


def check_rune():
    source = "".join(p.read_text() for p in (ROOT / "crates/imux/src").rglob("*.rs"))
    known = set(re.findall(r'function\("([a-z_]+)"', source))
    for f in pages() + glob.glob(str(ROOT / "examples/**/*.rn"), recursive=True):
        for n, line in enumerate(open(f), 1):
            for name in re.findall(r"imux::([a-z_]+)", line):
                if name not in known:
                    bad.append(f"{Path(f).relative_to(ROOT)}:{n}: no Rune function imux::{name}")


KEY_NAMES = {"comma": ",", "period": ".", "slash": "/", "space": "Space", "question": "?",
             "semicolon": ";", "colon": ":", "minus": "-", "bracketright": "]", "bracketleft": "[", "Escape": "Esc"}


@functools.lru_cache(None)
def defaults():
    """Every default imux has, keys and modes too: the example config it
    writes at its first start, in a throwaway folder."""
    import os
    import tempfile

    with tempfile.TemporaryDirectory() as work:
        env = dict(os.environ, SHELL="/bin/bash", IMUX_DIR=f"{work}/run",
                   XDG_STATE_HOME=f"{work}/state", XDG_CONFIG_HOME=f"{work}/cfg")
        os.makedirs(f"{work}/run", mode=0o700)
        for words in (("new", "-s", "defaults", "-d"), ("kill", "-t", "defaults")):
            done = subprocess.run([IMUX, *words], env=env, capture_output=True, text=True)
            if done.returncode:
                sys.exit(f"imux {' '.join(words)}: {done.stderr.strip()}")
        return Path(f"{work}/cfg/imux/config").read_text()


def check_leader():
    source = defaults()
    bound = set()
    for m in re.finditer(r'leader ((?:[^\s"\\]+ ){1,3})', source):
        keys = tuple(KEY_NAMES.get(k, k) for k in m.group(1).split())
        bound |= {keys[:i] for i in range(1, len(keys) + 1)}
    for f in pages():
        for n, line in enumerate(open(f), 1):
            for m in re.finditer(r"`(?:\$mod\+Space |\$mod\+o |Space )((?:[^\s`]{1,3} ?){1,3})`", line):
                keys = tuple(m.group(1).split())
                if keys and keys not in bound:
                    bad.append(f"{Path(f).relative_to(ROOT)}:{n}: no leader key Space {' '.join(keys)}")


def headings(path):
    out = set()
    for line in open(path):
        m = re.match(r"^#{1,6} (.+)$", line)
        if m:
            words = re.sub(r"[^\w\- ]", "", re.sub(r"[`*_]", "", m.group(1).strip().lower()))
            out.add(words.replace(" ", "-"))
    return out


def check_outside_links():
    outside = [ROOT / "README.md", ROOT / "CONTRIBUTING.md", ROOT / "CHANGELOG.md", ROOT / "vendor/README.md"]
    outside += [p for p in (ROOT / "examples").rglob("*.md")] + [p for p in (ROOT / "contrib").rglob("*.md")]
    for f in outside:
        if not f.exists():
            continue
        for n, line in enumerate(open(f), 1):
            for m in re.finditer(r"\]\(([^)#\s:]+\.md)(#[^)\s]+)?\)", line):
                target = (f.parent / m.group(1)).resolve()
                where = f"{f.relative_to(ROOT)}:{n}"
                if not target.exists():
                    bad.append(f"{where}: no file {m.group(1)}")
                elif m.group(2) and m.group(2)[1:] not in headings(target):
                    bad.append(f"{where}: no heading {m.group(1)}{m.group(2)}")


def check_next():
    for f in pages():
        text = open(f).read()
        for m in re.finditer(r"(?:^|\. )Next: ([^\n]+(?:\n[^\n]+)?)", text, re.M):
            if "](" not in m.group(1):
                n = text[: m.start()].count("\n") + 1
                bad.append(f"{Path(f).relative_to(ROOT)}:{n}: a Next: that is no link")


def blocks(lang_ok):
    for f in pages():
        if f.endswith("reference/cli.md"):
            continue
        text = open(f).read()
        for m in re.finditer(r"^( *)```([a-z]*)[^\n]*\n(.*?)^\1```", text, re.M | re.S):
            if lang_ok(m.group(2)):
                yield f"{Path(f).relative_to(ROOT)}:{text[: m.start()].count(chr(10)) + 1}", m.group(3)


def check_mod():
    """Every `$mod+KEY` the book names is bound by the default config.
    key-design.md names other programs' keys and the notation itself, so
    it is left out."""
    def norm(key):
        return {"Esc": "Escape", "Prior": "PageUp", "Next": "PageDown", "Enter": "Return"}.get(key, key)
    shown = subprocess.run([IMUX, "keys"], capture_output=True, text=True).stdout
    bound = {"+".join(map(norm, k.split("+"))) for k in re.findall(r"^\s+Alt\+(\S+)", shown, re.M)}
    source = defaults()
    bound |= {"+".join(map(norm, k.split("+"))) for k in re.findall(r"\$mod\+([^\s\"\\]+)", source)}
    for f in pages():
        if f.endswith("key-design.md"):
            continue
        for n, line in enumerate(open(f), 1):
            for m in re.finditer(r"`\$mod\+([^`\s]+)", line):
                key = m.group(1)
                if "…" in key or "/" in key or "arrows" in key:
                    continue
                if "+".join(map(norm, key.split("+"))) not in bound:
                    bad.append(f"{Path(f).relative_to(ROOT)}:{n}: $mod+{key} is bound to nothing")


def check_kinds(run):
    """Every kind of pane imux opens is on the pane-kinds page."""
    said = run("call", "-t", "check", "pane.open", '{"kind": "no-such-kind"}')
    found = re.search(r"no kind of pane no-such-kind: ([^\n\"]+)", said.stdout + said.stderr)
    if not found:
        bad.append(f"docs/pane-kinds.md: could not ask imux its kinds of pane: {(said.stdout + said.stderr).strip()[:120]}")
        return
    page = (ROOT / "docs/pane-kinds.md").read_text()
    for kind in [k.strip() for k in found.group(1).split(",")] + ["iterm"]:
        if f"`{kind}`" not in page:
            bad.append(f"docs/pane-kinds.md: kind of pane {kind} is not listed")


def check_call():
    """Every `imux call METHOD PARAMS` gives its parameters as JSON."""
    import json
    call = re.compile(r"imux call(?: -t \S+)? ([a-z][\w.]*) +('[^']*'|[^\s#`]+)")
    for f in pages():
        if "reference/cli.md" in f:
            continue
        lang = None
        for n, line in enumerate(open(f), 1):
            fence = re.match(r"\s*```+\{?(\w*)", line)
            if fence:
                lang = None if lang is not None else fence.group(1)
                continue
            if lang == "nu":
                continue  # the Nushell plugin's imux call takes a record
            for m in call.finditer(line):
                given = m.group(2)
                if given == "-" or given.startswith(('"$(', "|")):
                    continue  # stdin, made by the shell, or none
                try:
                    json.loads(given[1:-1] if given.startswith("'") else given)
                except ValueError:
                    bad.append(f"{Path(f).relative_to(ROOT)}:{n}: imux call {m.group(1)}: {given} is not JSON")


def check_readmes():
    """Every crate names a README crates.io can show: one that is there,
    and not a page of the book, whose links lead nowhere from there."""
    for manifest in sorted((ROOT / "crates").glob("*/Cargo.toml")):
        found = re.search(r'^readme = "([^"]+)"', manifest.read_text(), re.M)
        where = manifest.relative_to(ROOT)
        if not found:
            bad.append(f"{where}: no readme")
        elif not (manifest.parent / found.group(1)).is_file():
            bad.append(f"{where}: readme {found.group(1)} is not there")
        elif "docs/" in found.group(1):
            bad.append(f"{where}: readme {found.group(1)} is a page of the book")


def check_examples():
    import os
    import tempfile
    import time

    with tempfile.TemporaryDirectory() as work:
        env = dict(os.environ, SHELL="/bin/bash", IMUX_DIR=f"{work}/run",
                   XDG_STATE_HOME=f"{work}/state", XDG_CONFIG_HOME=f"{work}/cfg")
        os.makedirs(f"{work}/run", mode=0o700)
        os.makedirs(f"{work}/cfg/imux")

        def run(*words):
            return subprocess.run([IMUX, *words], env=env, capture_output=True, text=True)

        config = re.compile(r"^\s*(bindsym|leader |set \$mod|mode \"|passthrough|for_window)", re.M)
        for where, body in blocks(lambda lang: lang in ("", "text", "config")):
            if not config.search(body) or "…" in body:
                continue
            Path(f"{work}/ex.conf").write_text(body)
            done = run("new", "-s", "check", "-d", "--config", f"{work}/ex.conf")
            run("kill", "-t", "check")
            if done.returncode:
                bad.append(f"{where}: config example: {done.stderr.strip().splitlines()[-1]}")
        run("new", "-s", "check", "-d")
        check_kinds(run)
        run("kill", "-t", "check")
        for where, body in blocks(lambda lang: lang == "toml"):
            if not re.search(r"^\[task[.\]]", body, re.M):
                continue
            Path(f"{work}/plan.toml").write_text(body)
            done = run("dag", "--dry-run", f"{work}/plan.toml")
            if done.returncode:
                said = (done.stderr or done.stdout).strip().splitlines()
                bad.append(f"{where}: plan example: {said[-1] if said else done.returncode}")
        init = Path(f"{work}/cfg/imux/init.rn")
        log = Path(f"{work}/run/check.log")
        for where, body in blocks(lambda lang: lang in ("rust", "rune")):
            if "imux::" not in body:
                continue
            if "pub fn " not in body:
                body = "pub fn main() {\n" + body + "\n}\n"  # a snippet: run as a main
            elif "pub fn main" not in body:
                continue
            init.write_text(body)
            log.unlink(missing_ok=True)
            run("new", "-s", "check", "-d")
            time.sleep(1.5)
            run("kill", "-t", "check")
            said = log.read_text() if log.exists() else ""
            errors = [line for line in said.splitlines() if "script: error" in line]
            if errors:
                bad.append(f"{where}: Rune example: {errors[0]}")
        init.unlink(missing_ok=True)


check_next()
check_examples()
check_rune()
check_leader()
check_mod()
check_call()
check_readmes()
check_outside_links()
for line in sorted(set(bad)):
    print(line)
sys.exit(1 if bad else 0)
