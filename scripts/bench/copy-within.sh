#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/copy-within
port=${PORT:-20509}
client=vers=3,tcp,port=$port,mountport=$port,locallocks,nfc,nordirplus,rsize=262144,wsize=524288,readahead=5,dsize=65536
release() {
  local t=$SECONDS
  until umount $1 2>/dev/null; do
    (( SECONDS - t > 30 )) && { print "could not unmount $1; the server is left running"; exit 1; }
    perl -e 'select(undef,undef,undef,0.5)'
  done
}
rm -rf $W; mkdir -p $W/mnt
cp -c target/fixtures/blank-2g.img $W/vol.img
MNTR_NFS_WARM=0 MNTR_NFS_TRACE=1 MNTR_NFS_EXPORT=/s ${BIN:-./target/dev/release}/mntr-nfs serve $W/vol.img $port read-write 2> $W/server.log &
server=$!
until grep -q serving $W/server.log 2>/dev/null; do perl -e 'select(undef,undef,undef,0.1)'; done
mount_nfs -o $client 127.0.0.1:/s $W/mnt
python3 -I -c "import os; d=os.urandom(1<<20); f=open('$W/mnt/big.bin','wb'); [f.write(d) for _ in range(${MIB:-256})]; f.close()"
release $W/mnt
mount_nfs -o $client 127.0.0.1:/s $W/mnt
stat $W/mnt/mark-copy-1 > /dev/null 2>&1
started=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
${COPY:-cp} $W/mnt/big.bin $W/mnt/copy.bin 2> $W/copy-errors.txt
ended=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
stat $W/mnt/mark-check-1 > /dev/null 2>&1
cmp -s $W/mnt/big.bin $W/mnt/copy.bin && same=identical || same=DIFFERENT
[ "$(xattr $W/mnt/big.bin)" = "$(xattr $W/mnt/copy.bin)" ] && attributes="same attributes" || attributes="ATTRIBUTES DIFFER"
[ -s $W/copy-errors.txt ] && { print "FAIL  ${COPY:-cp} reported: $(sed "s|$W/mnt/||g" $W/copy-errors.txt)"; same="$same, COPY REPORTED AN ERROR"; }
release $W/mnt; kill -TERM $server; wait $server
python3 -I - $W/server.log ${MIB:-256} $(( ended - started )) "$same, $attributes" <<'SUMMARY'
import sys
log, mib, seconds, same = sys.argv[1], int(sys.argv[2]), float(sys.argv[3]), sys.argv[4]
phase, read, prefetched, chunks = "", 0, 0, 0
for line in open(log, errors="replace"):
    words = line.split()
    if line.startswith("name lookup "):
        name = bytes.fromhex(words[2]).decode(errors="replace")
        if name.startswith("mark-"):
            phase = name[5:].rsplit("-", 1)[0]
    elif phase == "copy" and line.startswith("read file"):
        read += int(words[6])
    elif phase == "copy" and line.startswith("prefetch file"):
        prefetched += int(words[6])
        chunks += 1
print(f"copy of {mib} MiB in {seconds:.2f} s ({same}): client READs {read / 2**20:.0f} MiB, server prefetch {prefetched / 2**20:.0f} MiB in {chunks} chunks, device reads {(read + prefetched) / 2**20 / mib:.2f} x the file")
SUMMARY
