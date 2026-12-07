#!/bin/zsh
set -u
cd "${0:A:h}/../.."
release() {
  local t=$SECONDS
  until umount $1 2>/dev/null; do
    (( SECONDS - t > 30 )) && { print "could not unmount $1; the server is left running"; exit 1; }
    perl -e 'select(undef,undef,undef,0.5)'
  done
}
W=$PWD/target/scratch/dev-server
port=${PORT:-20503}
client=vers=3,tcp,port=$port,mountport=$port,locallocks,nfc,nordirplus,rsize=${RSIZE:-1048576},wsize=524288,readahead=${READAHEAD:-1},dsize=65536
rm -rf $W; mkdir -p $W/mnt
cp -c target/fixtures/blank-2g.img $W/vol.img
MNTR_NFS_WARM=0 MNTR_NFS_TRACE=${TRACE:-1} MNTR_NFS_EXPORT=/s ${BIN:-./target/dev/release}/mntr-nfs serve $W/vol.img $port read-write 2> $W/server.log &
server=$!
until grep -q serving $W/server.log 2>/dev/null; do perl -e 'select(undef,undef,undef,0.1)'; done
mount_nfs -o $client 127.0.0.1:/s $W/mnt
lines=$(wc -l < $W/server.log)
MNT=$W/mnt "$@"
release $W/mnt; kill -TERM $server; wait $server
tail -n +$((lines + 1)) $W/server.log | awk '/ done /{t+=$8; n++} END{printf "server: %d calls, busy %.3f s, %.1f us per call\n", n, t/1e6, n ? t/n : 0}'
