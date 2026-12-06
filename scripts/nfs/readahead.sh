#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/readahead
nfs_options=$(grep -oE 'const NFS_OPTIONS: &str = "[^"]+"' crates/control/src/exports/mod.rs | sed -E 's/.*"(.*)"/\1/')
rm -rf $W; mkdir -p $W/mnt
cp -c target/fixtures/blank-2g.img $W/vol.img
MNTR_NFS_TRACE=1 MNTR_NFS_EXPORT=/r ./target/dev/release/mntr-nfs serve $W/vol.img 20502 read-write 2> $W/server.log &
server=$!
until grep -q serving $W/server.log 2>/dev/null; do perl -e 'select(undef,undef,undef,0.1)'; done
mount_nfs -o "$nfs_options,port=20502,mountport=20502" 127.0.0.1:/r $W/mnt
head -c $((300 << 20)) /dev/urandom > $W/mnt/big.bin
umount $W/mnt; mount_nfs -o "$nfs_options,port=20502,mountport=20502" 127.0.0.1:/r $W/mnt
before=$(wc -l < $W/server.log)
head -c 4096 $W/mnt/big.bin > /dev/null
perl -e 'select(undef,undef,undef,2)'
fetched=$(tail -n +$((before + 1)) $W/server.log | awk '/^read file/ {n++; bytes += $7} /^prefetch file/ {bytes += $7} END {printf "%d %d", n, bytes}')
umount $W/mnt; kill -TERM $server; wait $server
reads=${fetched% *}; bytes=${fetched#* }
print "touching 4 KiB of a 300 MiB file caused $reads READ requests for $((bytes >> 10)) KiB (daemon options: $nfs_options)"
(( bytes <= 2 << 20 )) && print "verdict: PASS" || print "verdict: FAIL (read-ahead floods slow disks when apps touch many files)"
