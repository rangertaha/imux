import sys, time, subprocess, os
sys.path.insert(0, os.path.dirname(__file__)); from mcp import Mcp
b = sys.argv[1]; N = int(sys.argv[2]) if len(sys.argv) > 2 else 23; T = os.environ.get("BENCH_DIR") or __import__("tempfile").mkdtemp(prefix="imux-bench-")
os.environ.update(IMUX_DIR=T+"/run", XDG_STATE_HOME=T+"/state", XDG_CONFIG_HOME=T+"/cfg")
subprocess.run(["tmux","-L","perf","kill-server"], stderr=subprocess.DEVNULL)
m = Mcp(b); m("start_session", name="load", command=["bash","--norc","--noprofile"])
subprocess.run(["tmux","-L","perf","new-session","-d","-x","240","-y","60", f"env IMUX_DIR={T}/run {b} attach -t load"])
time.sleep(1); m("wait_for", session="load")
spid=subprocess.run(["pgrep","-f",f"^{b} server -s load"],capture_output=True,text=True).stdout.split()[0]
def cpu():
    f=open(f"/proc/{spid}/stat").read().split(); return (int(f[13])+int(f[14]))/os.sysconf("SC_CLK_TCK")
def rss(): return int([l for l in open(f"/proc/{spid}/status") if l.startswith("VmRSS")][0].split()[1])//1024
def window(label, secs=5):
    c0=cpu(); time.sleep(secs); c1=cpu()
    lat=[]
    for _ in range(10):
        t=time.time(); m("list_panes", session="load"); lat.append((time.time()-t)*1000)
    lat.sort()
    print(f"{label:34} cpu {100*(c1-c0)/secs:5.1f}%  rss {rss():4}MB  control p50 {lat[5]:.1f}ms max {lat[-1]:.1f}ms")
window("1 idle pane")
# N panes: half on workspace 1, rest on 2 (unseen)
for i in range(N):
    if i == N//2: m("run_command", session="load", command="workspace 2")
    m("open_pane", session="load", command=["bash","--norc","--noprofile"])
window(f"{N+1} idle panes")
panes=[p for p in __import__("json").loads(m("list_panes", session="load")[0])]
for p in panes:
    m("type_text", session="load", pane=p["pane"], text="while :; do date +%T.%N; sleep 0.01; done", enter=True)
window(f"{N+1} panes, 100 lines/s each")
for p in panes:
    m("press_keys", session="load", pane=p["pane"], keys=["Ctrl+c"])
    m("type_text", session="load", pane=p["pane"], text="yes 'the quick brown fox jumps over the lazy dog' | head -c 20000000", enter=True)
window(f"{N+1} panes flooding (yes)", 3)
time.sleep(8)
window(f"{N+1} panes after the flood")
m("kill_session", session="load"); subprocess.run(["tmux","-L","perf","kill-server"], stderr=subprocess.DEVNULL)
