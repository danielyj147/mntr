#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/gaps
extra=${1:-}
delay=${MNTR_NFS_SLOW_DEVICE_MS:-6}
rm -rf $W; mkdir -p $W/mnt target/scratch/bench
[ -f target/scratch/bench/200m.bin ] || head -c $((200 << 20)) /dev/urandom > target/scratch/bench/200m.bin
cp -c target/fixtures/blank-2g.img $W/vol.img 2>/dev/null || cp -c target/fixtures/blank.img $W/vol.img
MNTR_NFS_SLOW_DEVICE_MS=$delay MNTR_NFS_TRACE=1 MNTR_NFS_EXPORT=/g ./target/dev/release/mntr-nfs serve $W/vol.img 20499 read-write 2> $W/server.log &
server=$!
until grep -q serving $W/server.log 2>/dev/null; do perl -e 'select(undef,undef,undef,0.1)'; done
mount_nfs -o vers=3,tcp,port=20499,mountport=20499,locallocks,nfc,nordirplus,rsize=1048576,wsize=1048576,readahead=128,dsize=65536$extra 127.0.0.1:/g $W/mnt
t0=$(perl -MTime::HiRes=time -e 'printf "%.2f", time')
cp target/scratch/bench/200m.bin $W/mnt/t.bin
t1=$(perl -MTime::HiRes=time -e 'printf "%.2f", time')
umount $W/mnt; kill -TERM $server; wait $server
python3 -I - $W/server.log "$(echo "$t1 - $t0" | bc)" "${extra:-none}" <<'PY'
import sys, re
events = [(int(m.group(1)), m.group(2), m.group(3), int(m.group(4))) for m in (re.match(r"(\d+) (call|done) xid ([0-9a-f]+) .*procedure (\d+)", l) for l in open(sys.argv[1])) if m]
calls = sorted(e[0] for e in events if e[1] == "call" and e[3] == 7)
gaps = sorted(b - a for a, b in zip(calls, calls[1:]))
starts = {e[2]: e[0] for e in events if e[1] == "call" and e[3] == 7}
ends = {e[2]: e[0] for e in events if e[1] == "done" and e[3] == 7}
depth = max(sum(1 for x, s in starts.items() if s <= t <= ends.get(x, 1e18)) for t in calls)
print(f"options {sys.argv[3]}: copy {float(sys.argv[2]):.1f} s, writes {len(calls)}, stalls over 1 s: {sum(1 for g in gaps if g > 1e6)}, max in flight {depth}")
PY
