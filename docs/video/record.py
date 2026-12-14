"""The README's video: a silent tour of imux, recorded with OBS from a
terminal window on this display, scripted so it is made again whenever
imux changes.

    python3 docs/video/record.py BIN_DIR [OUT_DIR]

BIN_DIR holds imux (target/debug or target/release). It needs a display
(X11), OBS Studio, qterminal, tmux, xdotool and ffmpeg (under i3, its
window floats by i3-msg). The terminal
runs an imux session in a throwaway home as user `demo`, the
repository's examples and history copied in, so nothing of the machine
shows. OBS records it with a profile and a scene collection of their
own (`imux-video`), and the person's own OBS settings are put back as
they were. Out: OUT_DIR/tour.mp4 and OUT_DIR/tour.gif (docs/img by
default).

The tour is the scenes below, each a few seconds of keys as a person
would press them: tiling, naming, tabs and stacks, a floating pane, a
plan of tasks, the scrollback, the pane search, the explode view.
"""

import glob
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time

BIN = os.path.abspath(sys.argv[1])
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
OUT = os.path.abspath(sys.argv[2]) if len(sys.argv) > 2 else os.path.join(ROOT, "docs", "img")
TMUX = ["tmux", "-L", "imux-video"]
# The window: 1600×900 pixels, its font big enough to read in a GIF.
WIDTH, HEIGHT, FONT = 1600, 900, 15
OBS_DIR = os.path.expanduser("~/.config/obs-studio")
NAME = "imux-video"


def keys(*words, pause=0.5):
    """Keys to the client, as tmux names them (`M-Enter`, `C-c`)."""
    for word in words:
        subprocess.run([*TMUX, "send-keys", "-t", "video", word], check=True)
        time.sleep(pause)


def text(chars, each=0.04):
    """Characters typed one at a time, as a person types."""
    for char in chars:
        sent = r"\;" if char == ";" else char
        subprocess.run([*TMUX, "send-keys", "-t", "video", "-l", sent], check=True)
        time.sleep(each)


def type_line(line, pause=0.8):
    """A line typed into the focused terminal: INPUT (i), the line,
    Enter, back to COMMAND ($mod+i)."""
    keys("i", pause=0.2)
    text(line)
    keys("Enter", pause=0.1)
    keys("M-i", pause=pause)


def command_line(line, pause=0.8):
    """A command on COMMAND's command line (`:`)."""
    keys(":", pause=0.3)
    text(line, 0.05)
    time.sleep(0.3)
    keys("Enter", pause=pause)


def tour():
    """The scenes, about a minute."""
    time.sleep(1.5)
    # Tiling: an editor, then panes beside and below, each named.
    type_line("nvim -R -u NONE -n -c 'syntax on' -c 'set number' examples/dag/demo.toml", 1.5)
    command_line("label editor", 0.6)
    keys("M-Enter", pause=1.2)
    type_line("git log --graph --color=always --format='%C(yellow)%h%Creset %<(40,trunc)%s' | head -20", 1.0)
    command_line("label history", 0.6)
    keys("s", pause=0.4)          # the next pane opens below
    keys("Enter", pause=1.2)
    type_line("tree -C -L 2 --noreport examples | head -18", 1.0)
    command_line("label files", 1.0)
    # Moving the focus about, vim's keys.
    keys("M-h", "M-l", "M-k", "M-j", pause=0.6)
    # The right column as tabs, then stacked, then split again.
    keys("M-k", pause=0.4)
    command_line("layout tabbed", 1.6)
    keys("M-j", pause=0.8)
    command_line("layout stacking", 1.6)
    command_line("layout splitv", 1.2)
    # A floating pane over the tiling, and back.
    keys("M-Enter", pause=1.2)
    command_line("floating toggle", 0.8)
    type_line("git show --stat=60 --color=always --format='%C(yellow)%h%Creset %<(50,trunc)%s%n' HEAD | head -14", 2.0)
    command_line("kill", 1.0)
    # A plan of tasks on a workspace of its own: a pane a task.
    command_line("workspace 2", 0.8)
    type_line("imux dag examples/dag/demo.toml", 8.0)
    command_line("workspace 1", 1.0)
    # The history's scrollback: a search, three lines selected.
    keys("M-l", "M-k", pause=0.5)
    keys("v", pause=0.4)
    keys("Enter", pause=0.6)
    keys("/", pause=0.3)
    text("FDC3", 0.12)
    keys("Enter", pause=0.8)
    keys("n", pause=0.6)
    keys("V", pause=0.3)
    keys("j", "j", pause=0.6)
    keys("q", pause=0.5)          # out of the scrollback: VISUAL
    keys("Escape", pause=0.8)     # COMMAND
    # The pane search over everything on screen.
    keys("/", pause=0.8)
    text("nvim", 0.15)
    time.sleep(1.6)
    keys("Escape", pause=0.8)
    # The tree drawn apart, and back.
    command_line("explode", 2.4)
    command_line("implode", 1.5)


def obs_files(window, out):
    """A profile and a scene collection of their own: the window captured
    at its size, recorded to `out`."""
    profile = os.path.join(OBS_DIR, "basic", "profiles", NAME)
    os.makedirs(profile, exist_ok=True)
    with open(os.path.join(profile, "basic.ini"), "w") as ini:
        ini.write(f"""[General]
Name={NAME}

[Output]
Mode=Simple

[SimpleOutput]
FilePath={out}
RecFormat2=mkv
RecQuality=HQ
RecEncoder=x264
Preset=veryfast

[Video]
BaseCX={WIDTH}
BaseCY={HEIGHT}
OutputCX={WIDTH}
OutputCY={HEIGHT}
FPSType=0
FPSCommon=30
""")
    title = subprocess.run(["xdotool", "getwindowname", window], capture_output=True, text=True).stdout.strip()
    capture = {"name": "terminal", "id": "xcomposite_input", "versioned_id": "xcomposite_input",
               "settings": {"capture_window": f"{window}\r\n{title}\r\nqterminal", "show_cursor": False},
               "enabled": True}
    scene = {"name": "video", "id": "scene", "versioned_id": "scene", "enabled": True,
             "settings": {"id_counter": 1, "custom_size": False, "items": [
                 {"name": "terminal", "visible": True, "locked": False, "rot": 0.0,
                  "pos": {"x": 0.0, "y": 0.0}, "scale": {"x": 1.0, "y": 1.0}, "align": 5,
                  # Fitted to the canvas, whatever the window's size.
                  "bounds_type": 2, "bounds_align": 0, "bounds": {"x": WIDTH, "y": HEIGHT}, "crop_left": 0, "crop_top": 0, "crop_right": 0, "crop_bottom": 0,
                  "id": 1}]}}
    collection = {"name": NAME, "current_scene": "video", "current_program_scene": "video",
                  "scene_order": [{"name": "video"}], "sources": [capture, scene], "groups": [],
                  "transitions": [], "current_transition": "Fade", "transition_duration": 300,
                  "quick_transitions": [], "saved_projectors": [], "modules": {}}
    import json
    with open(os.path.join(OBS_DIR, "basic", "scenes", f"{NAME}.json"), "w") as file:
        json.dump(collection, file)


def obs_settings():
    """The person's OBS settings that starting it with ours would change:
    kept, to put back."""
    return {path: open(path, "rb").read() for path in glob.glob(os.path.join(OBS_DIR, "*.ini"))}


def obs_quiet(kept):
    """No question on quitting while it records: asked, it would wait for
    an answer no one gives (put back with the rest)."""
    for path, data in kept.items():
        text = data.decode()
        if "ConfirmOnExit=true" in text:
            with open(path, "w") as file:
                file.write(text.replace("ConfirmOnExit=true", "ConfirmOnExit=false"))


def obs_put_back(kept):
    for path, data in kept.items():
        with open(path, "wb") as file:
            file.write(data)
    shutil.rmtree(os.path.join(OBS_DIR, "basic", "profiles", NAME), ignore_errors=True)
    for path in glob.glob(os.path.join(OBS_DIR, "basic", "scenes", f"{NAME}.json*")):
        os.remove(path)


def made(raw, out, took):
    """The recording as an MP4 (H.264, for the docs) and a GIF (for the
    README: 1000 pixels wide, 12 frames a second, its own palette)."""
    mp4 = os.path.join(out, "tour.mp4")
    gif = os.path.join(out, "tour.gif")
    # From the tour's start to its end, OBS's own start and stop cut.
    end = ["-ss", "1", "-t", f"{took + 1:.1f}"]
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", *end, "-i", raw, "-an", "-c:v", "libx264",
                    "-preset", "slow", "-crf", "24", "-pix_fmt", "yuv420p", "-movflags", "+faststart",
                    mp4], check=True)
    graph = ("fps=12,scale=1000:-1:flags=lanczos,split[a][b];"
             "[a]palettegen=max_colors=128:stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=3")
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", *end, "-i", raw, "-filter_complex", graph, gif],
                   check=True)
    for path in (mp4, gif):
        print(f"{os.path.relpath(path, ROOT)}: {os.path.getsize(path) // 1024} KiB")


def main():
    work = tempfile.mkdtemp(prefix="imux-video-")
    raw_dir = os.path.join(work, "raw")
    os.makedirs(raw_dir)
    shell = os.path.join(work, "shell")
    with open(shell, "w") as script:
        script.write("#!/bin/sh\nPS1='\\[\\033[1;36m\\]~/imux\\[\\033[0m\\] $ ' exec bash --norc --noprofile -i\n")
    os.chmod(shell, 0o755)
    env = dict(os.environ, IMUX_DIR=f"{work}/run", XDG_STATE_HOME=f"{work}/state",
               XDG_CONFIG_HOME=f"{work}/cfg", PATH=f"{BIN}:{os.environ['PATH']}",
               HOME=work, TERM="xterm-256color", COLORTERM="truecolor",
               SHELL=shell, USER="demo", LOGNAME="demo", GIT_PAGER="cat")
    for var in ("IMUX", "IMUX_SESSION", "TMUX"):
        env.pop(var, None)
    project = os.path.join(work, "imux")
    shutil.copytree(os.path.join(ROOT, "examples"), os.path.join(project, "examples"),
                    ignore=shutil.ignore_patterns("__pycache__"))
    subprocess.run(["git", "clone", "-q", "--depth", "40", f"file://{ROOT}", os.path.join(work, "git")],
                   check=True, capture_output=True)
    shutil.move(os.path.join(work, "git", ".git"), os.path.join(project, ".git"))
    # Its config: the plans' service on, for `imux dag`.
    os.makedirs(os.path.join(work, "cfg", "imux"))
    with open(os.path.join(work, "cfg", "imux", "config"), "w") as config:
        config.write("service dag on\n")
    # The terminal's own settings: no menu, no scrollbar, no tabs.
    qt = os.path.join(work, "qt", "qterminal.org")
    os.makedirs(qt)
    with open(os.path.join(qt, "qterminal.ini"), "w") as ini:
        ini.write(f"""[General]
fontFamily=Monospace
fontSize={FONT}
colorScheme=Linux
MenuVisible=false
HideTabBarWithOneTab=true
ScrollbarPosition=0
AskOnExit=false
SaveSizeOnExit=false
SavePosOnExit=false
BorderlessWindow=false
""")
    kept = obs_settings()
    terminal = obs = None
    subprocess.run([*TMUX, "kill-server"], stderr=subprocess.DEVNULL)
    try:
        subprocess.run([f"{BIN}/imux", "new", "-s", "demo", "-d"], env=env, check=True, cwd=project)
        subprocess.run([*TMUX, "new-session", "-d", "-s", "video", "-x", "160", "-y", "45",
                        f"{BIN}/imux attach -t demo"], env=dict(env, SHELL="/bin/sh"), check=True,
                       cwd=project)
        subprocess.run([*TMUX, "set", "-g", "status", "off"], check=True)
        subprocess.run([*TMUX, "set", "-g", "default-terminal", "tmux-256color"], check=False)
        subprocess.run([*TMUX, "set", "-g", "window-size", "latest"], check=False)
        terminal = subprocess.Popen(["qterminal", "-e", " ".join([*TMUX, "attach", "-t", "video"])],
                                    env=dict(os.environ, XDG_CONFIG_HOME=os.path.join(work, "qt")))
        found = subprocess.run(["xdotool", "search", "--sync", "--onlyvisible", "--pid", str(terminal.pid)],
                               capture_output=True, text=True, timeout=20).stdout.split()
        window = found[0]
        # Sized and placed, and looked at until it is: a window just
        # mapped may not take its size at the first asking.
        for _ in range(20):
            if shutil.which("i3-msg"):
                # A tiling window manager sizes its windows itself: this
                # one floats, at its size.
                subprocess.run(["i3-msg", "-q", f"[id={window}] floating enable, border none, "
                                f"resize set {WIDTH} px {HEIGHT} px, move position 80 px 80 px"],
                               check=False)
            else:
                subprocess.run(["xdotool", "windowsize", window, str(WIDTH), str(HEIGHT)], check=False)
                subprocess.run(["xdotool", "windowmove", window, "80", "80"], check=False)
            shape = subprocess.run(["xdotool", "getwindowgeometry", "--shell", window],
                                   capture_output=True, text=True).stdout
            if f"WIDTH={WIDTH}\n" in shape and f"HEIGHT={HEIGHT}\n" in shape:
                break
            time.sleep(0.5)
        else:
            sys.exit(f"record: the terminal never took {WIDTH}x{HEIGHT}: {shape}")
        subprocess.run(["xdotool", "windowactivate", window], check=False)
        time.sleep(2)
        obs_files(window, raw_dir)
        obs_quiet(kept)
        obs = subprocess.Popen(["obs", "--profile", NAME, "--collection", NAME, "--scene", "video",
                                "--startrecording", "--minimize-to-tray", "--disable-shutdown-check",
                                "--disable-updater"],
                               stdout=subprocess.DEVNULL, stderr=open(os.path.join(work, "obs.log"), "w"))
        end = time.time() + 30
        while not glob.glob(os.path.join(raw_dir, "*.mkv")) and time.time() < end:
            time.sleep(0.5)
        if not glob.glob(os.path.join(raw_dir, "*.mkv")):
            with open(os.path.join(work, "obs.log")) as log:
                said = log.read()[-2000:]
            sys.exit(f"record: OBS never started recording (it said: {said})")
        began = time.time()
        tour()
        took = time.time() - began
        obs.send_signal(signal.SIGINT)
        try:
            obs.wait(timeout=30)
        except subprocess.TimeoutExpired:
            obs.kill()  # its recording, Matroska, is whole as far as it went
            obs.wait()
        obs = None
        made(glob.glob(os.path.join(raw_dir, "*.mkv"))[0], OUT, took)
    finally:
        if obs is not None:
            obs.send_signal(signal.SIGINT)
            try:
                obs.wait(timeout=20)
            except subprocess.TimeoutExpired:
                obs.kill()
        obs_put_back(kept)
        subprocess.run([f"{BIN}/imux", "kill", "-t", "demo"], env=env, capture_output=True)
        subprocess.run([*TMUX, "kill-server"], stderr=subprocess.DEVNULL)
        if terminal is not None and terminal.poll() is None:
            terminal.terminate()
        shutil.rmtree(work, ignore_errors=True)


main()
