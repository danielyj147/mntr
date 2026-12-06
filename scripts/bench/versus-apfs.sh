#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/versus-apfs
BIN=${MNTR_BIN:-$PWD/target/dev/release}
WORKLOAD=$PWD/scripts/bench/workload.py
ENVS=(MNTR_IMAGES_ONLY=1 MNTR_LOG=$W/mntr.log MNTR_STATE_DIR=$W/state MNTR_SETTINGS_DIR=$W/settings MNTR_DESKTOP=0 MNTR_RSS_LIMIT_MIB=2048 ${MNTR_FLUSH_WITHIN_MS:+MNTR_FLUSH_WITHIN_MS=$MNTR_FLUSH_WITHIN_MS})
cli() { env ${ENVS[@]} $BIN/mntr "$@"; }
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > ${2:-60} )) && return 1; perl -e 'select(undef,undef,undef,0.2)'; done; }
mounted() { mount | grep -q " on /Volumes/$1 ("; }
attach() { diskutil image attach --noMount $1 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1; }
cleanup() {
  sudo -n pkill -TERM -f "^$BIN/mntr-daemon" 2>/dev/null
  for leftover in $(hdiutil info | awk -v dir="$W" '/image-path/ {path=$0} /^\/dev\/disk[0-9]+\t/ {if (index(path, dir)) print $1}' | sort -u); do hdiutil detach $leftover -force >/dev/null 2>&1; done
}
cleanup
sudo -n rm -rf $W/state $W/mntr.log $W/apfs.img $W/ntfs.img
mkdir -p $W
[ -f $W/source.bin ] || head -c $((1 << 30)) /dev/urandom > $W/source.bin
mkfile -n 8g $W/apfs.img
mkfile -n 8g $W/ntfs.img
mkntfs -F -f -q -L NTFSBENCH -c 4096 -s 512 -p 0 -H 0 -S 0 $W/ntfs.img >/dev/null 2>&1
apfs_dev=$(attach $W/apfs.img)
diskutil eraseDisk APFS APFSBENCH GPT $apfs_dev >/dev/null
sudo -n env ${ENVS[@]} MNTR_NFS_TRACE=${MNTR_NFS_TRACE:-0} $BIN/mntr-daemon 2>$W/trace.log >/dev/null &
wait_for "[ -S $W/state/control.sock ]" 10
ntfs_dev=""
mount_ntfs() {
  local lines=$(sudo -n wc -l < $W/mntr.log 2>/dev/null | tr -d ' ')
  ntfs_dev=$(attach $W/ntfs.img)
  diskutil mount ${ntfs_dev#/dev/} >/dev/null 2>&1
  wait_for "mounted NTFSBENCH" 60 && wait_for "tail -n +$(( ${lines:-0} + 1 )) $W/mntr.log | grep -q warmed" 120
}
remount() {
  if [ $1 = APFSBENCH ]; then
    diskutil unmountDisk $apfs_dev >/dev/null && diskutil mountDisk $apfs_dev >/dev/null
    wait_for "mounted APFSBENCH" 30
  else
    cli eject NTFSBENCH >/dev/null
    wait_for "! mounted NTFSBENCH" 30
    mount_ntfs
  fi
  sudo -n purge
}
print "NTFS $(cli writes | cut -d" " -f1-2)${MNTR_FLUSH_WITHIN_MS:+, MNTR_FLUSH_WITHIN_MS=$MNTR_FLUSH_WITHIN_MS}"
mount_ntfs
for phase in write-big read-big small-writes write-tree read-tree stat-tree renames remove; do
  for volume in APFSBENCH NTFSBENCH; do
    case $phase in read-*|stat-*) remount $volume ;; esac
    printf "%-10s " $volume
    python3 -I $WORKLOAD /Volumes/$volume $phase $W/source.bin
    case $phase in write-*|small-*) local t=$(perl -MTime::HiRes=time -e 'printf "%.3f", time'); sync; printf "%-10s %-34s %8.2f s\n" $volume "  then sync" $(( $(perl -MTime::HiRes=time -e 'printf "%.3f", time') - t )) ;; esac
  done
done
cli eject NTFSBENCH >/dev/null
cleanup
$BIN/mntr-census $W/ntfs.img check 2>&1 | grep -E "^(check verdict|dirty flag)"
[ "${MNTR_NFS_TRACE:-0}" = 1 ] && python3 -I $PWD/scripts/bench/trace-summary.py $W/trace.log
