#!/bin/zsh
set -u
cd "${0:A:h}/../.."
device=${1:?usage: listing-profile.sh <diskNsM> [volume mount point]}
V=${2:?usage: listing-profile.sh <diskNsM> <volume mount point>}
W=$PWD/target/scratch/listing-profile
N=$PWD/target/dev/release/mntr-nfs
LABEL=com.local.mntr
OPTIONS="vers=3,tcp,port=20521,mountport=20521,locallocks,nfc,rdonly,rsize=1048576,readahead=1,dsize=65536"
mkdir -p $W/mnt
now() { perl -MTime::HiRes=time -e 'printf "%.3f", time'; }
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > $2 )) && return 1; perl -e 'select(undef,undef,undef,0.25)'; done; }
relative=$(python3 -I - $V <<'PY'
import os, sys
root = sys.argv[1]
skip = {".Trashes", "System Volume Information", "$RECYCLE.BIN"}
best = (0, "")
for here, folders, files in os.walk(root):
    folders[:] = [f for f in folders if f not in skip]
    best = max(best, (len(folders) + len(files), os.path.relpath(here, root)))
print(best[1])
PY
)
summary() {
  python3 -I - $W/server.log $1 <<'PY'
import collections, re, sys
names = {1: "GETATTR", 3: "LOOKUP", 4: "ACCESS", 6: "READ", 16: "READDIR", 17: "READDIRPLUS"}
count, micros = collections.Counter(), collections.Counter()
lines = open(sys.argv[1]).read().splitlines()[int(sys.argv[2]):]
for line in lines:
    m = re.match(r"\d+ done xid \S+ procedure (\d+) micros (\d+)", line)
    if m:
        p = names.get(int(m[1]), m[1]); count[p] += 1; micros[p] += int(m[2])
print("   server time by request: " + ", ".join(f"{p} {count[p]}x {micros[p] / 1e6:.2f}s" for p in sorted(count, key=lambda p: -micros[p])))
PY
}
listing() {
  local mark=$(wc -l < $W/server.log | tr -d ' ')
  local t0=$(now); /bin/ls -l "$W/mnt/$relative" >/dev/null 2>&1; local t1=$(now)
  printf "%-34s %5.2f s\n" "$1" $(( t1 - t0 ))
  summary $mark
}
sudo -n launchctl bootout system/$LABEL >/dev/null 2>&1
wait_for "! pgrep -x mntr-daemon" 90
sudo -n dd if=/dev/r$device of=/dev/null bs=1m count=1024 iseek=$(( (RANDOM % 1000 + 1000) * 1024 )) 2>/dev/null
sudo -n env MNTR_NFS_WARM=${WARM:-1} MNTR_NFS_TRACE=1 SUDO_UID=$(id -u) SUDO_GID=$(id -g) MNTR_NFS_EXPORT=/b $N serve /dev/r$device 20521 2> $W/server.log &
wait_for "grep -q serving $W/server.log" 60
if [ "${WARM:-1}" = 1 ]; then wait_for "grep -q 'warm' $W/server.log" 300; grep "warm" $W/server.log; fi
mount_nfs -o $OPTIONS 127.0.0.1:/b $W/mnt
listing "cold server, cold client"
umount $W/mnt; mount_nfs -o $OPTIONS 127.0.0.1:/b $W/mnt
listing "warm server, cold client"
listing "warm server, warm client"
umount $W/mnt
sudo -n pkill -TERM -f "mntr-nfs serve /dev/r$device"
wait_for "! pgrep -f 'mntr-nfs serve /dev/r$device'" 30
rm -f $W/server.log
sudo -n launchctl bootstrap system /Library/LaunchDaemons/$LABEL.plist
wait_for "mount | grep -q ' on $V (nfs'" 120 && print "mntr is serving $V again"
