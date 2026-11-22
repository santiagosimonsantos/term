#!/usr/bin/env python3
# gui.sh <cmd…>: runs a GUI command as a child; on Hyprland its windows move silently to workspace $AGENT_WORKSPACE (default 5).
import json, os, subprocess, sys, threading, time

if len(sys.argv) < 2:
    sys.exit("uso: tools/gui.sh <comando> [args…]")

ws = int(os.environ.get("AGENT_WORKSPACE", "5"))
child = subprocess.Popen(sys.argv[1:])


def descendants(root):
    found, frontier = {root}, [root]
    while frontier:
        pid = frontier.pop()
        try:
            with open(f"/proc/{pid}/task/{pid}/children") as fh:
                kids = [int(k) for k in fh.read().split()]
        except OSError:
            continue
        for k in kids:
            if k not in found:
                found.add(k)
                frontier.append(k)
    return found


def mover():
    start = time.monotonic()
    while child.poll() is None:
        try:
            clients = json.loads(subprocess.run(["hyprctl", "clients", "-j"], capture_output=True, text=True).stdout or "[]")
        except (OSError, ValueError):
            return
        pids = descendants(child.pid)
        for c in clients:
            if c.get("pid") in pids and c.get("workspace", {}).get("id") != ws:
                subprocess.run(["hyprctl", "dispatch", f'hl.dsp.window.move({{ workspace = {ws}, window = "address:{c["address"]}", follow = false }})'],
                               capture_output=True)
        time.sleep(0.05 if time.monotonic() - start < 5 else 0.5)


if os.environ.get("HYPRLAND_INSTANCE_SIGNATURE"):
    threading.Thread(target=mover, daemon=True).start()
try:
    sys.exit(child.wait())
except KeyboardInterrupt:
    child.terminate()
    sys.exit(child.wait())
