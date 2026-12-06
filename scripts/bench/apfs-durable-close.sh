#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/apfs-durable-close
rm -rf $W; mkdir -p $W
hdiutil create -quiet -size 2g -fs APFS -volname APFSDURABLE -type SPARSE $W/apfs >/dev/null
device=$(hdiutil attach -nobrowse -mountpoint $W/mnt $W/apfs.sparseimage | awk '/^\/dev\/disk/{print $1}' | head -1)
python3 -I - $W/mnt <<'PY'
import fcntl, os, sys, time
root = sys.argv[1]
payload = os.urandom(4096)
def run(label, finish):
    folder = os.path.join(root, label.split()[0])
    os.makedirs(folder)
    started = time.perf_counter()
    for index in range(1000):
        with open(os.path.join(folder, f"f{index:04}"), "wb") as f:
            f.write(payload)
            finish(f)
    print(f"APFS, 1000 x 4 KiB files, {label:<44} {time.perf_counter() - started:6.2f} s")
run("closed only (the benchmark)", lambda f: None)
run("fsync before close (data handed to the drive)", lambda f: (f.flush(), os.fsync(f.fileno())))
run("F_FULLFSYNC before close (on permanent storage)", lambda f: (f.flush(), fcntl.fcntl(f.fileno(), fcntl.F_FULLFSYNC)))
PY
hdiutil detach -quiet $device
