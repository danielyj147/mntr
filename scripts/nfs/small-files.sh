#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/small
count=${1:-300}
rm -rf $W; mkdir -p $W/mnt
cp -c target/fixtures/blank-2g.img $W/vol.img
MNTR_NFS_SLOW_DEVICE_MS=${MNTR_NFS_SLOW_DEVICE_MS:-6} MNTR_NFS_TRACE=1 MNTR_NFS_EXPORT=/s ./target/dev/release/mntr-nfs serve $W/vol.img 20500 read-write 2> $W/server.log &
server=$!
until grep -q serving $W/server.log 2>/dev/null; do perl -e 'select(undef,undef,undef,0.1)'; done
mount_nfs -o vers=3,tcp,port=20500,mountport=20500,locallocks,nfc,nordirplus,rsize=1048576,wsize=524288,readahead=128,dsize=65536 127.0.0.1:/s $W/mnt
head -c 4096 /dev/urandom > $W/payload
mkdir $W/mnt/d
t0=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
for i in $(seq 1 $count); do cat $W/payload > $W/mnt/d/f$i; done
t1=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
t2=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
rm -rf $W/mnt/d
t3=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
umount $W/mnt; kill -TERM $server; wait $server
python3 -c "import sys; c=int(sys.argv[1]); a=float(sys.argv[3])-float(sys.argv[2]); b=float(sys.argv[5])-float(sys.argv[4]); print(f'{c} creates: {c/a:.0f} files/s; rm -rf: {(c+1)/b:.0f} entries/s')" $count $t0 $t1 $t2 $t3
awk '/ done /{n[$6]++; t[$6]+=$8} END{for (p in n) printf "  proc %2d count %5d total %7.0f ms avg %6.2f ms\n", p, n[p], t[p]/1000, t[p]/n[p]/1000}' $W/server.log | sort -k6 -rn | head -8
