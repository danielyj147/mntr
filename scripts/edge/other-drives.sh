#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/edge-other
BIN=$PWD/target/dev/release
fail=0
check() { if eval "$2"; then print "ok    $1"; else print "FAIL  $1"; fail=1; fi; }
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > ${2:-30} )) && return 1; perl -e 'select(undef,undef,undef,0.2)'; done; }
ENVS=(MNTR_IMAGES_ONLY=1 MNTR_LOG=$W/mntr.log MNTR_STATE_DIR=$W/state MNTR_SETTINGS_DIR=$W/settings MNTR_DESKTOP=0 MNTR_RSS_LIMIT_MIB=1024)
sudo -n pkill -f "^$BIN/mntr-daemon" 2>/dev/null
for leftover in $(hdiutil info | awk -v dir="$W" '/image-path/ {path=$0} /^\/dev\/disk[0-9]+[ \t]/ {if (index(path, dir)) print $1}' | sort -u); do hdiutil detach $leftover -force >/dev/null 2>&1; done
sudo -n rm -rf $W; mkdir -p $W
sudo -n env ${ENVS[@]} $BIN/mntr-daemon >/dev/null 2>&1 &
wait_for "[ -S $W/state/control.sock ]" 10
for kind in ExFAT:exfat MS-DOS:msdos APFS:apfs JHFS+:hfs; do
  format=${kind%%:*}; type=${kind##*:}; name=OTHER${type:u}
  hdiutil create -size 64m -fs $format -volname $name $W/$type.dmg >/dev/null 2>&1
  hdiutil attach $W/$type.dmg >/dev/null 2>&1
  wait_for "mount | grep -q \"on /Volumes/$name \"" 30
  perl -e 'select(undef,undef,undef,3)'
  mounted=$(mount | grep "on /Volumes/$name " | sed -E 's/.*\(([a-z0-9]+),.*/\1/')
  check "$format image is mounted by macOS as $type" '[ "$mounted" = $type ]'
  check "$format image is writable" 'print hello > /Volumes/$name/probe.txt && [ "$(cat /Volumes/$name/probe.txt)" = hello ]'
  hdiutil detach /Volumes/$name >/dev/null 2>&1
  check "$format image ejects normally" "wait_for '! mount | grep -q \"on /Volumes/$name \"' 20"
done
check "mntr never claimed or mounted any of them" '! grep -qi "OTHER" $W/mntr.log && ! mount | grep -q "OTHER.*(nfs"'
check "mntr status lists none of them" '! env ${ENVS[@]} $BIN/mntr status 2>&1 | grep -qi other'
sudo -n pkill -TERM -f "^$BIN/mntr-daemon"
(( fail == 0 )) && print "other-drives: PASS" || print "other-drives: FAIL"
