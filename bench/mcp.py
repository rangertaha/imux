import json, subprocess
class Mcp:
    def __init__(s, b):
        s.p = subprocess.Popen([b, "mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True); s.n = 0
        s.rpc("initialize", {"protocolVersion":"2025-06-18","capabilities":{}})
    def rpc(s, m, params=None):
        s.n += 1
        s.p.stdin.write(json.dumps({"jsonrpc":"2.0","id":s.n,"method":m,"params":params or {}})+"\n"); s.p.stdin.flush()
        return json.loads(s.p.stdout.readline())
    def __call__(s, _tool, **a):
        r = s.rpc("tools/call", {"name": _tool, "arguments": a})["result"]
        return r["content"][0]["text"], r["isError"]
