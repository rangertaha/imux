"""An example extension: a command, a key, a bar segment, and a count of
the panes opened, in a few lines (docs/extending.md).

    ~/.config/imux/extensions/greeter.toml:
        description = "Says hello"
        command = ["python3", "/path/to/examples/extensions/greeter.py"]
"""

import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from imux import Kernel  # noqa: E402

kernel = Kernel("greeter", capabilities=["commands"])
opened = 0


@kernel.method("command.greet")
def greet(params, role):
    return "hello " + (params["args"] or "there") + " (from " + role + ")"


def count(data):
    global opened
    opened += 1
    kernel.publish("greeter.opened", {"count": opened})


kernel.call("command.register", name="greet", help="says hello")
kernel.call("keys.bind", keys="$mod+z", command="greet from a key")
kernel.call("bar.set", segment="greeter", text="greeter: ready")
kernel.on("pane.opened", count)
kernel.run()
