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
W=$PWD/target/scratch/read-transport
port=20502
client=vers=3,tcp,port=$port,mountport=$port,locallocks,nfc,nordirplus,rsize=${RSIZE:-1048576},wsize=524288,readahead=${READAHEAD:-1},dsize=65536
rm -rf $W; mkdir -p $W/mnt
cp -c target/fixtures/blank-2g.img $W/vol.img
MNTR_NFS_WARM=0 MNTR_NFS_TRACE=1 MNTR_NFS_EXPORT=/s ${BIN:-./target/dev/release}/mntr-nfs serve $W/vol.img $port read-write 2> $W/server.log &
server=$!
until grep -q serving $W/server.log 2>/dev/null; do perl -e 'select(undef,undef,undef,0.1)'; done
mount_nfs -o $client 127.0.0.1:/s $W/mnt
head -c $((512 << 20)) /dev/urandom > $W/mnt/big
release $W/mnt
mount_nfs -o $client 127.0.0.1:/s $W/mnt
lines=$(wc -l < $W/server.log)
t=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
cat $W/mnt/big > /dev/null
e=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
release $W/mnt; kill -TERM $server; wait $server
busy=$(tail -n +$((lines + 1)) $W/server.log | awk '/ done .* procedure 6 /{t+=$8; n++} END{printf "%d READs, server busy %.2f s", n, t/1e6}')
python3 -c "import sys; s=float(sys.argv[2])-float(sys.argv[1]); print(f'read 512 MiB warm on the server: {512/s:.0f} MiB/s ({s:.2f} s), ' + sys.argv[3])" $t $e "$busy"
