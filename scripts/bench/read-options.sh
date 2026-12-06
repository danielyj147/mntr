#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/read-options
M=$W/mnt-$$
BIN=${BIN:-$PWD/target/dev/release}
port=20507
source=$W/vol.img
serve() {
  MNTR_NFS_WARM=0 MNTR_NFS_TRACE=${TRACE:-0} MNTR_NFS_EXPORT=/s $BIN/mntr-nfs serve $source $port read-write 2> $W/server.log &
  server=$!
  until grep -q serving $W/server.log 2>/dev/null; do perl -e 'select(undef,undef,undef,0.1)'; done
  mount_nfs -o vers=3,tcp,port=$port,mountport=$port,locallocks,nfc,wsize=524288,dsize=65536,$1 127.0.0.1:/s $M
}
stop() {
  local t=$SECONDS
  until umount $M 2>/dev/null; do
    (( SECONDS - t > 30 )) && { print "could not unmount $M; leaving the server running"; exit 1; }
    perl -e 'select(undef,undef,undef,0.5)'
  done
  kill -TERM $server; wait $server
}
mkdir -p $M
if [ ! -f $W/vol.img ]; then
  cp -c target/fixtures/blank-2g.img $W/vol.img
  serve rsize=1048576,readahead=1
  python3 -I scripts/bench/workload.py $M write-big target/scratch/versus-apfs/source.bin >/dev/null
  python3 -I scripts/bench/workload.py $M write-tree >/dev/null
  stop
fi
if [ "${RAW:-0}" = 1 ]; then
  attached=$(diskutil image attach --noMount $W/vol.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1)
  source=${attached/disk/rdisk}
fi
for setting in ${=${CONFIGS:-1048576:1 524288:3 1048576:4}}; do
  serve "rsize=${setting%%:*},readahead=${setting##*:}"
  sudo -n purge
  big=$(python3 -I scripts/bench/workload.py $M read-big | awk '{print $(NF-3)}')
  stop
  cp $W/server.log $W/big-${setting%%:*}-${setting##*:}${RAW:+-raw}.log
  serve "rsize=${setting%%:*},readahead=${setting##*:}"
  sudo -n purge
  tree=$(python3 -I scripts/bench/workload.py $M read-tree | awk '{print $(NF-5)}')
  stop
  cp $W/server.log $W/tree-${setting%%:*}-${setting##*:}${RAW:+-raw}.log
  print "rsize ${setting%%:*} readahead ${setting##*:}: read 1 GiB ${big} s, read 2000-file tree ${tree} s"
done
rmdir $M
[ "${RAW:-0}" = 1 ] && hdiutil detach $attached >/dev/null 2>&1
