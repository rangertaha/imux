import sys, time, re, subprocess, os
sys.path.insert(0, os.path.dirname(__file__)); from mcp import Mcp
b = sys.argv[1]; T = os.environ.get("BENCH_DIR") or __import__("tempfile").mkdtemp(prefix="imux-bench-")
env = dict(os.environ, IMUX_DIR=T+"/run", XDG_STATE_HOME=T+"/state", XDG_CONFIG_HOME=T+"/cfg")
os.environ.update(env)
subprocess.run(["tmux","-L","perf","kill-server"], stderr=subprocess.DEVNULL)
m = Mcp(b)
m("start_session", name="perf", command=["bash","--norc","--noprofile"])
subprocess.run(["tmux","-L","perf","new-session","-d","-x","200","-y","50", f"env IMUX_DIR={T}/run XDG_STATE_HOME={T}/state XDG_CONFIG_HOME={T}/cfg {b} attach -t perf"])
time.sleep(1)
m("wait_for", session="perf")
def run(cmd, mark):
    m("type_text", session="perf", text=f"TIMEFORMAT='{mark[:2]}''{mark[2:]} %R'; time ({cmd}) >/dev/tty", enter=True)
    t, e = m("wait_for", session="perf", text=f"{mark} ", timeout_ms=120000)
    return re.search(mark + r" ([0-9.]+)", t).group(1)
spid = subprocess.run(["pgrep","-f",f"^{b} server -s perf"],capture_output=True,text=True).stdout.split()[0]
def cpu(): 
    f=open(f"/proc/{spid}/stat").read().split(); return (int(f[13])+int(f[14]))/os.sysconf("SC_CLK_TCK")
for name, cmd in [("seq 2M","seq 1 2000000"), ("base64 of 50MB", "head -c 50000000 /dev/urandom | base64 -w 120"), ("colours", "for i in $(seq 1 200000); do printf '\\e[3%dm%06d\\e[0m ' $((i%8)) $i; done; echo")]:
    c0=cpu(); r=run(cmd, "MARK"+str(abs(hash(name))%1000)); c1=cpu()
    rss=[l for l in open(f"/proc/{spid}/status") if l.startswith("VmRSS")][0].split()[1]
    print(f"{name:22} wall {r}s  server cpu {c1-c0:.2f}s  rss {int(rss)//1024}MB")
m("kill_session", session="perf")
subprocess.run(["tmux","-L","perf","kill-server"], stderr=subprocess.DEVNULL)
