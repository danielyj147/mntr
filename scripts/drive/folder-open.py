import os
import subprocess
import sys
import time

VOLUME = sys.argv[1] if len(sys.argv) > 1 else sys.exit(f"usage: {sys.argv[0]} <volume mount point>")
DISK = sys.argv[2] if len(sys.argv) > 2 else "disk6"
FOLDERS = int(sys.argv[3]) if len(sys.argv) > 3 else 3
VISIBLE = 50
LABEL = "com.local.mntr"
LOG = "/var/log/mntr.log"
SKIP = {".Trashes", "System Volume Information", "$RECYCLE.BIN"}


def run(*command):
    subprocess.run(command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def daemon_running():
    return subprocess.run(["pgrep", "-x", "mntr-daemon"], stdout=subprocess.DEVNULL).returncode == 0


candidates = []
for here, subfolders, files in os.walk(VOLUME):
    subfolders[:] = [f for f in subfolders if f not in SKIP]
    candidates.append((len(files), here))
chosen = [here for _, here in sorted(candidates, reverse=True)[2:2 + FOLDERS]]

run("sudo", "-n", "launchctl", "bootout", f"system/{LABEL}")
while daemon_running():
    time.sleep(0.25)
run("sudo", "-n", "dd", f"if=/dev/r{DISK}s2", "of=/dev/null", "bs=1m", "count=1024", "iseek=2500000")
lines = sum(1 for _ in open(LOG))
run("sudo", "-n", "launchctl", "bootstrap", "system", f"/Library/LaunchDaemons/{LABEL}.plist")
while not any("warmed" in line for line in open(LOG).read().splitlines()[lines:]):
    time.sleep(0.5)

for folder in chosen:
    started = time.time()
    names = sorted(os.listdir(folder), key=str.lower)
    for name in names:
        os.lstat(os.path.join(folder, name))
    listed = time.time() - started
    visible = [os.path.join(folder, n) for n in names if not n.startswith(".")][:VISIBLE]
    started = time.time()
    subprocess.run(["file", "-bL", "--mime-type", "--", *visible], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    typed = time.time() - started
    print(f"{len(names):5d} entries: list + stat {listed:5.2f} s | type of first {len(visible)} files {typed:5.2f} s")
