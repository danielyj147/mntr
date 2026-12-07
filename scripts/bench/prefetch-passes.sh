#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/prefetch-passes
port=${PORT:-20512}
client=vers=3,tcp,port=$port,mountport=$port,locallocks,nfc,nordirplus,rsize=262144,wsize=524288,readahead=5,dsize=65536
release() {
  local t=$SECONDS
  until umount $1 2>/dev/null; do
    (( SECONDS - t > 30 )) && { print "could not unmount $1; the server is left running"; exit 1; }
    perl -e 'select(undef,undef,undef,0.5)'
  done
}
remount() { release $W/mnt; mount_nfs -o $client 127.0.0.1:/s $W/mnt; }
rm -rf $W; mkdir -p $W/mnt
cp -c target/fixtures/blank-2g.img $W/vol.img
MNTR_NFS_WARM=0 MNTR_NFS_TRACE=1 MNTR_NFS_EXPORT=/s ${BIN:-./target/dev/release}/mntr-nfs serve $W/vol.img $port read-write 2> $W/server.log &
server=$!
until grep -q serving $W/server.log 2>/dev/null; do perl -e 'select(undef,undef,undef,0.1)'; done
mount_nfs -o $client 127.0.0.1:/s $W/mnt
python3 -I -c "import os; d=os.urandom(1<<20); f=open('$W/mnt/big.bin','wb'); [f.write(d) for _ in range(256)]; f.close()"
for pass in first second; do
  remount
  stat $W/mnt/mark-$pass-1 > /dev/null 2>&1
  cat $W/mnt/big.bin > /dev/null
done
remount
stat $W/mnt/mark-writes-1 > /dev/null 2>&1
python3 -I - $W/mnt <<'READ'
import os, sys
root = sys.argv[1]
with open(os.path.join(root, "big.bin"), "rb") as f:
    for index in range(256):
        f.read(1 << 20)
        if index in (40, 80, 120):
            with open(os.path.join(root, f"note-{index}.txt"), "wb") as note:
                note.write(b"x")
READ
stat $W/mnt/mark-end-1 > /dev/null 2>&1
release $W/mnt; kill -TERM $server; wait $server
python3 -I - $W/server.log <<'SUMMARY'
import sys
from collections import Counter
phase, chunks, reads = "", Counter(), Counter()
for line in open(sys.argv[1], errors="replace"):
    words = line.split()
    if line.startswith("name lookup "):
        name = bytes.fromhex(words[2]).decode(errors="replace")
        if name.startswith("mark-"):
            phase = name[5:].rsplit("-", 1)[0]
    elif line.startswith("prefetch file"):
        chunks[phase] += 1
    elif line.startswith("read file"):
        reads[phase] += int(words[6])
for phase, label in (("first", "first read of 256 MiB"), ("second", "same file read again"), ("writes", "read while 3 small files are written")):
    print(f"{label}: {chunks[phase]} prefetched MiB, client READs {reads[phase] >> 20} MiB")
SUMMARY
