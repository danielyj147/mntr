#!/bin/zsh
set -eu
cd "${0:A:h}/../.."
W=$PWD/target/windows
N=$PWD/target/dev/release/mntr-nfs
PORT=20510
mkdir -p $W
attach() { hdiutil attach -imagekey diskimage-class=CRawDiskImage -nomount $1 | awk '/^\/dev\/disk/{print $1}' | head -1; }
ntfs_partition() { diskutil list $1 | awk '/Microsoft Basic Data|Windows_NTFS|ExFAT|Microsoft/ {print $NF}' | tail -1; }
serve_and_mount() {
  $N serve /dev/r$1 $PORT read-write 2> $W/server.log &
  server=$!
  until grep -q serving $W/server.log 2>/dev/null; do perl -e 'select(undef,undef,undef,0.1)'; done
  mkdir -p $W/mnt
  mount_nfs -o vers=3,tcp,port=$PORT,mountport=$PORT,locallocks,nfc,nordirplus,rsize=1048576,wsize=524288 127.0.0.1:/ $W/mnt
}
unmount_and_stop() { umount $W/mnt; kill -TERM $server; wait $server || true; tail -1 $W/server.log; }

rm -f $W/base.img $W/control.img $W/written.img $W/recovered.img $W/mntr-control.vhd $W/mntr-written.vhd $W/mntr-recovered.vhd
mkfile -n 2g $W/base.img
disk=$(attach $W/base.img)
diskutil partitionDisk ${disk#/dev/} 1 GPT ExFAT MNTRCHK 100% >/dev/null
part=$(ntfs_partition ${disk#/dev/})
diskutil unmount $part >/dev/null
start=$(( $(diskutil info -plist $part | plutil -extract PartitionMapPartitionOffset raw -) / 512 ))
mkntfs -f -q -L MNTRCHK -p $start -H 255 -S 63 /dev/$part
print "partition $part starts at sector $start; formatted NTFS"
hdiutil detach $disk >/dev/null
cp -c $W/base.img $W/control.img
cp -c $W/base.img $W/written.img
cp -c $W/base.img $W/recovered.img

disk=$(attach $W/written.img); part=$(ntfs_partition ${disk#/dev/})
serve_and_mount $part
python3 -I scripts/windows/workload.py $W/mnt
unmount_and_stop
./target/dev/release/mntr-census /dev/r$part check 2>&1 | grep -E "^(dirty flag|check verdict)"
hdiutil detach $disk >/dev/null

disk=$(attach $W/recovered.img); part=$(ntfs_partition ${disk#/dev/})
serve_and_mount $part
python3 -I scripts/windows/workload.py $W/mnt > /dev/null 2>&1 &
work=$!
perl -e 'select(undef,undef,undef,6)'
kill -9 $server; wait $server 2>/dev/null || true
kill $work 2>/dev/null || true
umount -f $W/mnt 2>/dev/null || true
print "killed mntr mid-workload: dirty flag $(./target/dev/release/mntr-census /dev/r$part 2>&1 | awk '/^dirty flag/{print $3}')"
serve_and_mount $part
print "recovery: $(head -1 $W/server.log)"
unmount_and_stop
./target/dev/release/mntr-census /dev/r$part check 2>&1 | grep -E "^(dirty flag|check verdict)"
hdiutil detach $disk >/dev/null

for name in control written recovered; do python3 -I scripts/windows/make-vhd.py $W/$name.img $W/mntr-$name.vhd; done
(cd $W && rm -f mntr-chkdsk.zip && zip -q -9 mntr-chkdsk.zip mntr-control.vhd mntr-written.vhd mntr-recovered.vhd)
ls -lh $W/mntr-chkdsk.zip | awk '{print "archive", $5, $NF}'
