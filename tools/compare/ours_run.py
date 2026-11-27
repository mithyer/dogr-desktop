"""Run our live example (release build) with one fixed workload and measure it, the twin of herdr_run.py.

usage: ours_run.py screen|idle|flood [seconds]
"screen" runs screen.py and saves the window screenshot as $DOGR_COMPARE_DIR/ours.png (the twin of `herdr_run.py screen`).
The window is resized to 980x720 so that the grid is 120x37, the same as herdr-app's pane (hc get t1 says cols 120, rows 37).
"""
import json, os, subprocess, sys, time

# Our release build: `cargo build --release -p dogr-app --example live` in the workspace root.
SRC = os.path.dirname(os.path.abspath(__file__))
BIN = os.environ.get("DOGR_LIVE_BIN", os.path.join(SRC, "..", "..", "target", "release", "examples", "live"))
WORK = os.environ.get("DOGR_COMPARE_DIR", "/tmp/dogr-compare")
RUN = f"{WORK}/ours-run"


def cpu_rss(pid):
    """CPU seconds used so far and resident megabytes of a process (from ps)."""
    out = subprocess.run(["ps", "-o", "time=,rss=", "-p", str(pid)], capture_output=True, text=True).stdout.split()
    parts = out[0].replace(".", ":").split(":")
    seconds = 0.0
    for p in parts[:-1]:
        seconds = seconds * 60 + float(p)
    return seconds + float(parts[-1]) / 100, int(out[1]) / 1024


def front(pid):
    subprocess.run(["osascript", "-e", f'tell application "System Events" to set frontmost of (first process whose unix id is {pid}) to true'], capture_output=True)


def main():
    os.makedirs(WORK, exist_ok=True)
    mode = sys.argv[1]
    seconds = int(sys.argv[2]) if len(sys.argv) > 2 else 10
    subprocess.run(["rm", "-rf", RUN]); os.makedirs(RUN)
    if mode == "screen":
        argv = [BIN, "--exec", "python3", "-u", f"{SRC}/screen.py"]
    elif mode == "idle":
        argv = [BIN, "--exec", "/bin/sh", "-c", f"sleep 3; stty size > {RUN}/size; sleep 100000"]
    else:
        argv = [BIN, "--exec", f"{SRC}/flood.sh", RUN]
    log = open(f"{WORK}/ours.log", "w")
    env = dict(os.environ, DOGR_STATS="1")
    app = subprocess.Popen(argv, env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log)
    result = {"mode": mode}
    try:
        wid = None
        for _ in range(100):
            out = subprocess.run(["agent-desktop", "list-windows", "--app", "live"], capture_output=True, text=True).stdout
            try:
                wins = json.loads(out[out.index("{"):])["data"]
            except Exception:
                wins = []
            if wins:
                wid = wins[0]["id"]; break
            time.sleep(0.2)
        subprocess.run(["agent-desktop", "resize-window", "--window-id", wid, "--width", "980", "--height", "720"], capture_output=True)
        front(app.pid)
        time.sleep(4)
        if mode == "screen":
            front(app.pid)
            time.sleep(1)
            subprocess.run(["agent-desktop", "screenshot", "--window-id", wid, f"{WORK}/ours.png"], capture_output=True)
            result["window"] = wid
        elif mode == "idle":
            c0, _ = cpu_rss(app.pid); t0 = time.monotonic()
            time.sleep(seconds)
            c1, rss = cpu_rss(app.pid)
            result["idle cpu % and rss MB"] = [round((c1 - c0) / (time.monotonic() - t0) * 100, 2), round(rss)]
        else:
            c0, _ = cpu_rss(app.pid); t0 = time.monotonic()
            open(f"{RUN}/trigger", "w").close()
            while not os.path.exists(f"{RUN}/done"):
                time.sleep(0.01)
                if time.monotonic() - t0 > 120: sys.exit("flood did not finish in 120 s")
            t1 = time.monotonic()
            time.sleep(2)
            c1, rss = cpu_rss(app.pid)
            result["flood seconds until the program finished"] = round(t1 - t0, 2)
            result["app cpu seconds (flood + 2 s drain)"] = round(c1 - c0, 2)
            result["rss MB"] = round(rss)
        if mode != "screen":
            result["grid (rows cols)"] = open(f"{RUN}/size").read().strip() if os.path.exists(f"{RUN}/size") else "unknown"
    finally:
        subprocess.run(["agent-desktop", "close-app", "live"], capture_output=True)
        time.sleep(1)
        if app.poll() is None:
            app.terminate(); app.wait(timeout=10)
    lines = [l for l in open(f"{WORK}/ours.log") if l.startswith("stats:")]
    if mode == "flood":
        frames = [int(l.split()[1]) for l in lines]
        result["frames per second during flood (peak, total)"] = [max(frames) if frames else 0, sum(frames)]
    print(json.dumps(result, indent=1))

main()
