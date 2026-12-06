#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/daemon-disk-error
BIN=$PWD/target/dev/release
fail=0
check() { if eval "$2"; then print "ok    $1"; else print "FAIL  $1"; fail=1; fi; }
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > ${2:-30} )) && return 1; perl -e 'select(undef,undef,undef,0.2)'; done; }
ENVS=(MNTR_IMAGES_ONLY=1 MNTR_LOG=$W/mntr.log MNTR_STATE_DIR=$W/state MNTR_SETTINGS_DIR=$W/settings MNTR_DESKTOP=0 MNTR_FLUSH_WITHIN_MS=${MNTR_FLUSH_WITHIN_MS:-1000})
cli() { env ${ENVS[@]} $BIN/mntr "$@"; }
detach_leftovers() {
  for leftover in $(hdiutil info | awk -v dir="$W" '/image-path/ {path=$0} /^\/dev\/disk[0-9]+\t/ {if (index(path, dir)) print $1}' | sort -u); do hdiutil detach $leftover -force >/dev/null 2>&1; done
}
sudo -n pkill -f "^$BIN/mntr-daemon" 2>/dev/null
detach_leftovers
sudo -n rm -rf $W; mkdir -p $W/host
hdiutil create -size 120m -fs APFS -volname MNTRHOST $W/host.dmg >/dev/null
host_dev=$(hdiutil attach -nobrowse -mountpoint $W/host $W/host.dmg | awk '/^\/dev\/disk/{print $1}' | head -1)
mkfile -n 1g $W/host/ntfs.img
mkntfs -F -f -q -L SMALLHOST -c 4096 -s 512 -p 0 -H 0 -S 0 $W/host/ntfs.img >/dev/null 2>&1
print "host volume free before: $(df -m $W/host | awk 'NR==2 {print $4}') MiB"
sudo -n env ${ENVS[@]} $BIN/mntr-daemon >/dev/null 2>&1 &
wait_for "[ -S $W/state/control.sock ]" 10
dev=$(diskutil image attach --noMount $W/host/ntfs.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1)
diskutil mount ${dev#/dev/} >/dev/null 2>&1
check "daemon took the volume over NFS" 'wait_for "mount | grep -q \"on /Volumes/SMALLHOST (nfs\"" 60'
head -c $((300 << 20)) /dev/urandom > $W/big.bin
perl -e 'alarm 120; exec @ARGV' cp $W/big.bin /Volumes/SMALLHOST/big.bin 2> $W/cp.err
copied=$?
print "      cp exit $copied: $(head -1 $W/cp.err | sed -E 's|/Volumes/[^:]*|<file>|')"
check "the copy that outgrew the disk failed instead of succeeding" '[ $copied -ne 0 ]'
check "the daemon logged the disk write failure" 'wait_for "grep -q \"background write to the disk failed\" $W/mntr.log" 10'
print "      $(grep -m1 "background write to the disk failed" $W/mntr.log | cut -c31- | cut -c1-200)"
print hello > /Volumes/SMALLHOST/after.txt 2> $W/after.err
check "later writes are refused while the failure stands" '[ ! -s /Volumes/SMALLHOST/after.txt ] || [ -s $W/after.err ]'
cli eject SMALLHOST > $W/eject.out 2>&1
print "      eject: $(tail -1 $W/eject.out)"
sudo -n pkill -TERM -f "^$BIN/mntr-daemon"
wait_for "! pgrep -f '^$BIN/mntr-daemon'" 60
detach_leftovers
hdiutil detach $host_dev -force >/dev/null 2>&1
(( fail == 0 )) && print "disk-error: PASS" || print "disk-error: FAIL"
