#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/apfs-write-lag
rounds=${ROUNDS:-5}
gap=${GAP:-45}
rm -rf $W; mkdir -p $W/mnt
hdiutil create -quiet -size 2g -fs APFS -volname APFSLAG -type SPARSE $W/apfs >/dev/null
attached=$(hdiutil attach -nobrowse -mountpoint $W/mnt $W/apfs.sparseimage)
disks=$(print -r -- "$attached" | grep -oE '^/dev/disk[0-9]+' | sort -u | sed 's|/dev/||' | tr '\n' ' ')
print "APFS volume on an image attached as $disks"
sudo -n fs_usage -w -f diskio > $W/io.log 2>/dev/null &
watcher=$!
perl -e 'select(undef,undef,undef,2)'
python3 -I - $W/mnt $rounds $gap > $W/writes.log <<'PY'
import datetime, os, sys, time
root, rounds, gap = sys.argv[1], int(sys.argv[2]), float(sys.argv[3])
for index in range(rounds):
    print(datetime.datetime.now().strftime("%H:%M:%S.%f"), flush=True)
    with open(os.path.join(root, f"file-{index}"), "wb") as f:
        f.write(os.urandom(4096))
    time.sleep(gap)
PY
sudo -n pkill -INT -x fs_usage; wait $watcher 2>/dev/null
hdiutil detach -quiet $W/mnt
python3 -I - $W/writes.log $W/io.log $disks <<'PY'
import re, sys
def seconds(stamp):
    h, m, s = stamp.split(":")
    return int(h) * 3600 + int(m) * 60 + float(s)
writes = [seconds(line.strip()) for line in open(sys.argv[1]) if line.strip()]
disks = sys.argv[3].split()
device_writes = {"WrData": [], "WrMeta": []}
for line in open(sys.argv[2], errors="replace"):
    found = re.match(r"(\d+:\d+:\d+\.\d+)\s+(WrData|WrMeta)", line)
    if found and any(re.search(rf"/dev/{disk}(?![0-9])", line) for disk in disks):
        device_writes[found.group(2)].append(seconds(found.group(1)))
def lags(kind):
    found = []
    for when in writes:
        after = [at for at in device_writes[kind] if at >= when]
        found.append("none" if not after else f"{after[0] - when:.1f} s")
    return ", ".join(found)
print(f"APFS, a 4 KiB file created and closed: its data reaches the disk after {lags('WrData')}")
print(f"APFS, the same files: the metadata that makes them exist on disk after {lags('WrMeta')}")
PY
rm -f $W/io.log
