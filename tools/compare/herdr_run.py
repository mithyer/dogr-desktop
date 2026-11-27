"""Run herdr-app (our scratch release build) isolated, with one fixed workload, and measure it.

usage: herdr_run.py screen|idle|flood [seconds]

The app runs on its own home, settings and core session under $DOGR_COMPARE_DIR/h (the recipe of herdr-app's own
scripts/bench.py); update, telemetry and feedback addresses point at a closed local port. Nothing of the owner's is
touched. Workloads are programs started with argv, never a shell, so no history file is written.
"""
import json
import os
import shutil
import subprocess
import sys
import time

# Where the scratch files live (matches the /tmp/dogr-* cleanup pattern of tools/clean-target.sh) and where this folder is.
WORK = os.environ.get("DOGR_COMPARE_DIR", "/tmp/dogr-compare")
SRC = os.path.dirname(os.path.abspath(__file__))
# herdr-app's release build, made in a scratch target:
#   CARGO_TARGET_DIR=/tmp/dogr-herdr-app/target cargo +1.95.0 build --release --locked   (inside the herdr-app clone)
BIN = os.environ.get("HERDR_APP_BIN", "/tmp/dogr-herdr-app/target/release/herdr-app")
ROOT = f"{WORK}/h"
SESSION = "hc" + str(os.getpid())[-5:]
DEAD = "http://127.0.0.1:9/"


def env():
    """The isolated environment of the app, its commands and the `hc` calls."""
    e = dict(os.environ)
    e.update(
        HERDR_APP_HOME=f"{ROOT}/home",
        HC_SESSION=SESSION,
        XDG_STATE_HOME=f"{ROOT}/state",
        XDG_CONFIG_HOME=f"{ROOT}/config",
        XDG_DATA_HOME=f"{ROOT}/data",
        XDG_CACHE_HOME=f"{ROOT}/cache",
        PYTHONIOENCODING="utf-8",
        HERDR_APP_NO_SOUND="1",
        HERDR_APP_BENCH=f"{ROOT}/frames.jsonl",
        HERDR_RELEASES_URL=DEAD,
        HERDR_TELEMETRY_URL=DEAD,
        HERDR_FEEDBACK_URL=DEAD,
    )
    for key in ("HC_SOCKET", "HC_TERMINAL_ID", "HC_TERMINAL_SOCKET", "HC_SCOPE"):
        e.pop(key, None)
    return e


def do(command, args=None):
    """Send a command to the open window (`herdr-app do`), retrying while it is still starting."""
    cmd = [BIN, "do", command] + ([json.dumps(args)] if args else [])
    for _ in range(60):
        out = subprocess.run(cmd, env=env(), capture_output=True, text=True)
        if out.returncode == 0 or "unavailable" not in out.stdout + out.stderr:
            break
        time.sleep(0.25)
    if out.returncode != 0:
        sys.exit(f"do {command} failed: {out.stdout}{out.stderr}")
    return json.loads(out.stdout or "{}")


def cpu_rss(pid):
    """CPU seconds used so far and resident megabytes of a process (from ps)."""
    out = subprocess.run(["ps", "-o", "time=,rss=", "-p", str(pid)], capture_output=True, text=True).stdout.split()
    parts = out[0].replace(".", ":").split(":")  # [h:]m:s.cc
    secs = [float(p) for p in parts[:-1]]
    centis = float(parts[-1]) / 100
    seconds = 0.0
    for p in secs:
        seconds = seconds * 60 + p
    return seconds + centis, int(out[1]) / 1024


def idle_cpu(pid, seconds):
    """Average CPU percent of one core over `seconds`, plus the resident size at the end."""
    c0, _ = cpu_rss(pid)
    t0 = time.monotonic()
    time.sleep(seconds)
    c1, rss = cpu_rss(pid)
    return round((c1 - c0) / (time.monotonic() - t0) * 100, 2), round(rss)


def front(pid):
    """Bring the process's window to the front, which drawing needs."""
    subprocess.run(["osascript", "-e", f'tell application "System Events" to set frontmost of (first process whose unix id is {pid}) to true'], capture_output=True)


def window_id():
    """The id agent-desktop gives the app's window."""
    out = subprocess.run(["agent-desktop", "list-windows", "--app", "herdr-app"], capture_output=True, text=True).stdout
    return json.loads(out)["data"][0]["id"]


def frames():
    """Sum the per-interval counters the app writes when HERDR_APP_BENCH is set."""
    totals = {}
    try:
        for line in open(f"{ROOT}/frames.jsonl"):
            if line.strip():
                for k, v in json.loads(line).items():
                    if isinstance(v, (int, float)):
                        totals[k] = totals.get(k, 0) + v
    except OSError:
        pass
    return totals


def main():
    os.makedirs(WORK, exist_ok=True)
    mode = sys.argv[1]
    seconds = int(sys.argv[2]) if len(sys.argv) > 2 else 10
    shutil.rmtree(ROOT, ignore_errors=True)
    os.makedirs(f"{ROOT}/home")
    json.dump({"frame.welcomed": True, "layout": "main"}, open(f"{ROOT}/home/shared.json", "w"))
    # Same look as our window: dark, the atom-one-dark theme, font size 14 (the default), no zoom.
    json.dump({"zoom": 1.0, "appearance": "dark", "theme": "atom-one-dark"}, open(f"{ROOT}/home/settings.json", "w"))
    # Pretend this version was already run, so the What's new window does not open over the terminal.
    json.dump({"last_run": "0.1.17", "presented": []}, open(f"{ROOT}/home/update-notes.json", "w"))
    app = None
    result = {"mode": mode, "session": SESSION}
    try:
        core = subprocess.run(["hc", "server", "start"], env=env(), capture_output=True, text=True)
        if core.returncode:
            sys.exit(f"core failed: {core.stdout}{core.stderr}")
        log = open(f"{ROOT}/app.log", "w")
        app = subprocess.Popen([BIN], env=env(), stdin=subprocess.DEVNULL, stdout=log, stderr=log)
        for _ in range(100):
            if subprocess.run([BIN, "status"], env=env(), capture_output=True, timeout=5).returncode == 0:
                break
            time.sleep(0.2)
        else:
            sys.exit("the app did not come up")
        time.sleep(1.0)
        front(app.pid)
        if mode == "screen":
            do("space.new", {"name": "cmp", "folder": WORK, "argv": ["python3", "-u", f"{SRC}/screen.py"]})
            time.sleep(3)
            front(app.pid)
            time.sleep(1)
            wid = window_id()
            subprocess.run(["agent-desktop", "screenshot", "--window-id", wid, f"{WORK}/theirs.png"], capture_output=True)
            result["window"] = wid
        elif mode == "grid":
            do("space.new", {"name": "grid", "folder": WORK, "argv": ["/bin/sh", "-c", "sleep 100000"]})
            time.sleep(3)
            print(subprocess.run(["hc", "get", "t1"], env=env(), capture_output=True, text=True).stdout[:1500])
        elif mode == "idle":
            do("space.new", {"name": "idle", "folder": WORK, "argv": ["/bin/sh", "-c", "sleep 100000"]})
            time.sleep(4)
            front(app.pid)
            result["idle cpu % and rss MB"] = idle_cpu(app.pid, seconds)
        elif mode == "flood":
            run = f"{ROOT}/run"
            os.makedirs(run)
            do("space.new", {"name": "flood", "folder": WORK, "argv": [f"{SRC}/flood.sh", run]})
            time.sleep(4)
            front(app.pid)
            before = frames()
            c0, _ = cpu_rss(app.pid)
            t0 = time.monotonic()
            open(f"{run}/trigger", "w").close()
            while not os.path.exists(f"{run}/done"):
                time.sleep(0.01)
                if time.monotonic() - t0 > 120:
                    sys.exit("flood did not finish in 120 s")
            t1 = time.monotonic()
            time.sleep(2)  # let the app drain what is still queued
            c1, rss = cpu_rss(app.pid)
            after = frames()
            result["flood seconds until the program finished"] = round(t1 - t0, 2)
            result["app cpu seconds (flood + 2 s drain)"] = round(c1 - c0, 2)
            result["rss MB"] = round(rss)
            result["counters during flood"] = {k: round(after.get(k, 0) - before.get(k, 0), 1) for k in ("window", "terminal", "grid") if k in after}
    finally:
        if app and app.poll() is None:
            app.terminate()
            try:
                app.wait(timeout=10)
            except subprocess.TimeoutExpired:
                app.kill()
                app.wait()
        out = subprocess.run(["hc", "ls", "--json"], env=env(), capture_output=True, text=True).stdout
        for t in json.loads(out or "{}").get("terminals", []):
            subprocess.run(["hc", "kill", t["address"]], env=env(), capture_output=True)
        subprocess.run(["hc", "server", "stop"], env=env(), capture_output=True)
    print(json.dumps(result, indent=1))


main()
