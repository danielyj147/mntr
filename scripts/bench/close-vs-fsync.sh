#!/bin/zsh
cd "${0:A:h}/../.."
W=$PWD/target/scratch/close-vs-fsync
port=20513
release() { local t=$SECONDS; until umount $1 2>/dev/null; do (( SECONDS - t > 30 )) && exit 1; perl -e 'select(undef,undef,undef,0.5)'; done; }
for extra in "" ",async"; do
  rm -rf $W; mkdir -p $W/mnt
  cp -c target/fixtures/blank-2g.img $W/vol.img
  MNTR_NFS_WARM=0 MNTR_NFS_TRACE=1 MNTR_NFS_EXPORT=/s ./target/dev/release/mntr-nfs serve $W/vol.img $port read-write 2> $W/server.log &
  server=$!
  until grep -q serving $W/server.log 2>/dev/null; do perl -e 'select(undef,undef,undef,0.1)'; done
  mount_nfs -o vers=3,tcp,port=$port,mountport=$port,locallocks,nfc,nordirplus,rsize=262144,wsize=524288,readahead=5,dsize=65536$extra 127.0.0.1:/s $W/mnt
  python3 -I - $W/mnt <<'PY'
import os, sys, time
root = sys.argv[1]
def mark(name):
    try: os.stat(os.path.join(root, name))
    except FileNotFoundError: pass
data = os.urandom(64 << 10)
mark("mark-close-1")
for i in range(5):
    with open(os.path.join(root, f"closed-{i}"), "wb") as f: f.write(data)
mark("mark-fsync-1")
for i in range(5):
    with open(os.path.join(root, f"synced-{i}"), "wb") as f:
        f.write(data); f.flush(); os.fsync(f.fileno())
mark("mark-idle-1")
time.sleep(40)
mark("mark-end-1")
PY
  release $W/mnt; kill -TERM $server; wait $server
  print "== options: default${extra}"
  python3 -I - $W/server.log <<'PY'
import sys
from collections import Counter
phase, commits, writes = "", Counter(), Counter()
for line in open(sys.argv[1], errors="replace"):
    w = line.split()
    if line.startswith("name lookup "):
        name = bytes.fromhex(w[2]).decode(errors="replace")
        if name.startswith("mark-"): phase = name[5:].rsplit("-", 1)[0]
    elif line.startswith("commit file"): commits[phase] += 1
    elif line.startswith("write file"): writes[(phase, w[-1])] += 1
for phase, label in (("close", "5 files written and closed"), ("fsync", "5 files written, fsynced, closed"), ("idle", "the next 40 s")):
    stab = ", ".join(f"stable={s}: {n}" for (p, s), n in sorted(writes.items()) if p == phase)
    print(f"{label}: COMMITs {commits[phase]}, WRITEs {stab or 0}")
PY
done
