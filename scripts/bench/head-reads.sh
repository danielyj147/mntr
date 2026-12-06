#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/head-reads
M=$W/mnt-$$
BIN=${BIN:-$PWD/target/dev/release}
port=20505
release() {
  local t=$SECONDS
  until umount $1 2>/dev/null; do
    (( SECONDS - t > 30 )) && { print "could not unmount $1; the server is left running"; exit 1; }
    perl -e 'select(undef,undef,undef,0.5)'
  done
}
rm -rf $W; mkdir -p $M
cp -c target/fixtures/blank-2g.img $W/vol.img
MNTR_NFS_WARM=0 MNTR_NFS_TRACE=1 MNTR_NFS_EXPORT=/s $BIN/mntr-nfs serve $W/vol.img $port read-write 2> $W/server.log &
server=$!
until grep -q serving $W/server.log 2>/dev/null; do perl -e 'select(undef,undef,undef,0.1)'; done
mount_nfs -o vers=3,tcp,port=$port,mountport=$port,locallocks,nfc 127.0.0.1:/s $M
for i in 1 2 3 4 5 6 7 8; do head -c $((64 << 20)) /dev/urandom > $M/video$i.bin; done
release $M
for setting in ${=${CONFIGS:-1048576:1 524288:3 262144:7}}; do
  mount_nfs -o vers=3,tcp,port=$port,mountport=$port,locallocks,nfc,wsize=524288,dsize=65536,rsize=${setting%%:*},readahead=${setting##*:} 127.0.0.1:/s $M
  ls -l $M > /dev/null
  lines=$(wc -l < $W/server.log)
  for i in 1 2 3 4; do head -c 4096 $M/video$i.bin > /dev/null; done
  for i in 5 6 7 8; do file -b $M/video$i.bin > /dev/null; done
  perl -e 'select(undef,undef,undef,1.5)'
  release $M
  tail -n +$((lines + 1)) $W/server.log | awk -v label="rsize ${setting%%:*} readahead ${setting##*:}" '
    /^read file/ { n++; total += $7; if (!($3 in seen)) { seen[$3] = 1; files++ } }
    /^prefetch file/ { total += $7; prefetched += $7 }
    END { printf "%s: %d READs, %.1f MiB fetched (%.1f MiB by server prefetch)", label, n, total / 1048576, prefetched / 1048576; printf " for 4 head reads + 4 file(1) type checks (%.2f MiB per file)\n", total / 1048576 / (files ? files : 1) }'
done
kill -TERM $server; wait $server
rmdir $M
