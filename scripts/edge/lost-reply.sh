#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/edge-lost-reply
BIN=${BIN:-$PWD/target/dev/release}
SERVER=${SERVER_PORT:-20611}
PROXY=${PROXY_PORT:-20612}
client=vers=3,tcp,port=$PROXY,mountport=$PROXY,locallocks,nfc,nordirplus,rsize=262144,wsize=524288,readahead=5,dsize=65536
now() { perl -MTime::HiRes=time -e 'printf "%.3f", time'; }
since() { perl -e "printf '%.1f', $(now) - $1"; }
remount() { umount $W/mnt 2>/dev/null || umount -f $W/mnt; mount_nfs -o $client 127.0.0.1:/s $W/mnt; }
rm -rf $W; mkdir -p $W/mnt
cp -c target/fixtures/blank.img $W/vol.img
MNTR_NFS_WARM=0 MNTR_NFS_EXPORT=/s $BIN/mntr-nfs serve $W/vol.img $SERVER read-write 2> $W/server.log &
server=$!
until grep -q serving $W/server.log 2>/dev/null; do perl -e 'select(undef,undef,undef,0.1)'; done
python3 -I scripts/edge/rpc-proxy.py $PROXY $SERVER $W/poison > $W/proxy.log 2>&1 &
proxy=$!
until grep -q proxying $W/proxy.log 2>/dev/null; do perl -e 'select(undef,undef,undef,0.1)'; done
mount_nfs -o $client 127.0.0.1:/s $W/mnt
head -c 65536 /dev/urandom > $W/mnt/a.bin
remount
print system-error > $W/poison
t=$(now); cat $W/mnt/a.bin > /dev/null 2> $W/cat.err; code=$?
print "reply replaced by an RPC system error: cat exit $code after $(since $t) s: $(sed "s|$W/mnt/||" $W/cat.err)"
rm -f $W/poison
cat $W/mnt/a.bin > /dev/null && print "after the error, the same read works again"
remount
print drop > $W/poison
t=$(now); cat $W/mnt/a.bin > /dev/null 2> $W/cat.err &
reader=$!
perl -e "select(undef,undef,undef,${DROP_WAIT:-45})"
kill -0 $reader 2>/dev/null && print "reply never sent: cat is still waiting after $(since $t) s"
rm -f $W/poison
t2=$(now); while kill -0 $reader 2>/dev/null && (( $(since $t2 | cut -d. -f1) < ${AFTER_WAIT:-120} )); do perl -e "select(undef,undef,undef,0.5)"; done
kill -0 $reader 2>/dev/null && print "replies flow again, but cat is still waiting after $(since $t) s" || print "once replies flow again, cat finished after $(since $t) s"
umount $W/mnt 2>/dev/null || umount -f $W/mnt
kill $proxy $server 2>/dev/null
