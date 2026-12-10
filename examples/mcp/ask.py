#!/usr/bin/env python3
"""One MCP tool called from a shell, as an agent calls it: the handshake,
the call, and its answer printed (structured content when it has some,
else its text).

    examples/mcp/ask.py session_overview
    examples/mcp/ask.py run_shell_command '{"command": "ls", "new_pane": true}'
    examples/mcp/ask.py --list            # the tools, each with its title
    examples/mcp/ask.py --short session_overview   # a line a field

It runs `imux mcp`, as Claude Code or any MCP client would.
"""

import json
import shutil
import subprocess
import sys


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    short = sys.argv[1] == "--short"
    if short:
        del sys.argv[1]
    listing = sys.argv[1] == "--list"
    asked = (
        {"method": "tools/list"}
        if listing
        else {
            "method": "tools/call",
            "params": {
                "name": sys.argv[1],
                "arguments": json.loads(sys.argv[2]) if len(sys.argv) > 2 else {},
            },
        }
    )
    lines = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize",
         "params": {"protocolVersion": "2025-11-25", "capabilities": {},
                    "clientInfo": {"name": "ask.py", "version": "1"}}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {"jsonrpc": "2.0", "id": 2, **asked},
    ]
    out = subprocess.run(
        ["imux", "mcp"],
        input="".join(json.dumps(line) + "\n" for line in lines),
        capture_output=True, text=True, check=True,
    ).stdout
    answer = json.loads(out.strip().splitlines()[-1])
    result = answer.get("result", answer)
    if listing:
        for tool in result["tools"]:
            hints = tool.get("annotations", {})
            kind = ("reads" if hints.get("readOnlyHint")
                    else "destroys" if hints.get("destructiveHint") else "acts")
            print(f"{tool['name']:<20} {kind:<9} {tool.get('title', '')}")
        return
    if "structuredContent" in result and short:
        width = shutil.get_terminal_size().columns
        for key, value in result["structuredContent"].items():
            listed = isinstance(value, list) and value and isinstance(value[0], dict)
            rows = value if listed else [value]
            for at, row in enumerate(rows):
                if isinstance(row, dict):  # what is said, not what is empty
                    row = {k: v for k, v in row.items()
                           if v not in (None, [], {}) and k != "description"}
                label = key if at == 0 else ""
                print(f"{label:<15} {json.dumps(row, separators=(',', ':'))}"[:width])
    elif "structuredContent" in result:
        print(json.dumps(result["structuredContent"], indent=2))
    else:
        print(result["content"][0]["text"])
    if result.get("isError"):
        sys.exit(1)


main()
