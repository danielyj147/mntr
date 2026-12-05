import os
import subprocess
import sys
import time

VOLUME = sys.argv[1] if len(sys.argv) > 1 else sys.exit(f"usage: {sys.argv[0]} <volume mount point>")
DISK = sys.argv[2] if len(sys.argv) > 2 else "disk6"
POOL = int(sys.argv[3]) if len(sys.argv) > 3 else 2000
LABEL = "com.local.mntr"
PLIST = f"/Library/LaunchDaemons/{LABEL}.plist"
LOG = "/var/log/mntr.log"
SKIP = {".Trashes", "System Volume Information", "$RECYCLE.BIN"}


def run(*command):
    subprocess.run(command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def daemon_running():
    return subprocess.run(["pgrep", "-x", "mntr-daemon"], stdout=subprocess.DEVNULL).returncode == 0


def transfers():
    out = subprocess.run(["iostat", "-d", "-I", DISK], capture_output=True, text=True).stdout.splitlines()
    return int(out[-1].split()[1])


def cold_listing(label, folder):
    before, started = transfers(), time.time()
    subprocess.run(["/bin/ls", "-l", folder], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    print(f"{label:<44} {time.time() - started:5.2f} s, {transfers() - before:4d} disk transfers")


folders = []
for here, subfolders, files in os.walk(VOLUME):
    subfolders[:] = [f for f in subfolders if f not in SKIP]
    real = [f for f in files if not f.startswith("._")]
    folders.append((len(real), here, real))
folders.sort(reverse=True)
first, second = folders[0][1], folders[1][1]
pool = []
for _, here, files in folders[2:]:
    for name in files:
        path = os.path.join(here, name)
        if len(pool) < POOL and os.path.getsize(path) > 1 << 20:
            pool.append(path)

run("sudo", "-n", "launchctl", "bootout", f"system/{LABEL}")
while daemon_running():
    time.sleep(0.25)
run("sudo", "-n", "dd", f"if=/dev/r{DISK}s2", "of=/dev/null", "bs=1m", "count=1024", "iseek=2000000")
lines = sum(1 for _ in open(LOG))
run("sudo", "-n", "launchctl", "bootstrap", "system", PLIST)
while True:
    fresh = open(LOG).read().splitlines()[lines:]
    warmed = [line[30:] for line in fresh if "warmed" in line]
    if warmed:
        print(warmed[0])
        break
    time.sleep(0.5)

cold_listing("folder A cold, right after warm-up:", first)
started, total = time.time(), 0
for path in pool:
    try:
        with open(path, "rb") as f:
            total += len(f.read(65536))
            f.seek(os.fstat(f.fileno()).st_size // 2)
            total += len(f.read(65536))
    except OSError:
        pass
print(f"read {total / 1048576:.0f} MiB as small reads from {len(pool)} other files in {time.time() - started:.1f} s")
cold_listing("folder B cold, after those small reads:", second)
