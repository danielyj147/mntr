#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/edge-upgrade
BIN=${BIN:-$PWD/target/dev/release}
OLD=${OLD_BIN:?set OLD_BIN to the release folder of the previous version}
fail=0
options() { nfsstat -m $V 2>/dev/null | awk '/Current mount parameters/ {now=1} now && /NFS parameters/ {print; exit}'; }
check() { if eval "$2"; then print "ok    $1"; else print "FAIL  $1"; fail=1; fi; }
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > ${2:-30} )) && return 1; perl -e 'select(undef,undef,undef,0.2)'; done; }
ENVS=(MNTR_IMAGES_ONLY=1 MNTR_LOG=$W/mntr.log MNTR_STATE_DIR=$W/state MNTR_SETTINGS_DIR=$W/settings MNTR_DESKTOP=0 MNTR_RSS_LIMIT_MIB=1024)
stop_all() {
  for daemon in $BIN/mntr-daemon $OLD/mntr-daemon; do sudo -n pkill -f "^$daemon" 2>/dev/null; done
  for leftover in $(hdiutil info | awk -v dir="$W" '/image-path/ {path=$0} /^\/dev\/disk[0-9]+[ \t]/ {if (index(path, dir)) print $1}' | sort -u); do hdiutil detach $leftover -force >/dev/null 2>&1; done
}
mounted_by_the_previous_version_then_updated() {
  stop_all
  sudo -n rm -rf $W; mkdir -p $W
  cp -c target/fixtures/blank-2g.img $W/vol.img
  label=$($BIN/mntr-census $W/vol.img 2>/dev/null | awk -F'"' '/^label/ {print $2}')
  V=/Volumes/$label
  sudo -n env ${ENVS[@]} $OLD/mntr-daemon >/dev/null 2>&1 &
  wait_for "[ -S $W/state/control.sock ]" 10
  dev=$(diskutil image attach --noMount $W/vol.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1)
  diskutil mount ${dev#/dev/} >/dev/null 2>&1
  check "the previous version mounts the drive" "wait_for 'mount | grep -q \"on $V (nfs\"' 40"
  mkdir -p $V/folder
  print red > $V/folder/tagged.txt; xattr -w com.example.colour red $V/folder/tagged.txt
  print plain > $V/folder/plain.txt
  /bin/ls -la $V/folder >/dev/null
  perl -e 'select(undef,undef,undef,3)'
  exec 3< $V/folder/plain.txt
  sudo -n pkill -9 -f "^$OLD/mntr-daemon"
  print "      killed the previous version's daemon with a file open; its mount stays"
  sudo -n rm -f $W/state/control.sock
  sudo -n env ${ENVS[@]} $BIN/mntr-daemon >/dev/null 2>&1 3<&- &
  check "the new version answers the existing mount" "wait_for '[ -f $V/folder/tagged.txt ]' 60"
  perl -e 'select(undef,undef,undef,6)'
  check "while a file is open the old mount stays and keeps serving it" 'options | grep -q rdirplus && ! options | grep -q nordirplus && [ "$(cat <&3)" = plain ]'
}

print "== the file is closed"
mounted_by_the_previous_version_then_updated
exec 3<&-
check "once the file is closed the drive is mounted again with the current options" "wait_for 'options | grep -q nordirplus' 30"
print new > $V/folder/new.txt
/bin/ls -la $V/folder >/dev/null
check "a file tagged before the update still shows its attribute" '[ "$(xattr -p com.example.colour $V/folder/tagged.txt 2>&1)" = red ]'
check "an attribute can be added to an untagged file" 'xattr -w com.example.colour blue $V/folder/plain.txt 2>/dev/null && [ "$(xattr -p com.example.colour $V/folder/plain.txt 2>&1)" = blue ]'
env ${ENVS[@]} $BIN/mntr eject $label >/dev/null 2>&1
check "eject detaches the image" "wait_for '! hdiutil info | grep -q $W/vol.img' 30"
sudo -n pkill -TERM -f "^$BIN/mntr-daemon"
check "the volume checks clean" '$BIN/mntr-census $W/vol.img check 2>&1 | grep -q "^check verdict     CLEAN"'

print "== the user ejects the drive before the remount"
mounted_by_the_previous_version_then_updated
umount -f $V 2>/dev/null || sudo -n umount -f $V
exec 3<&-
perl -e 'select(undef,undef,undef,12)'
check "an ejected drive stays ejected" '! mount | grep -q "on $V (nfs" && ! /usr/bin/grep -aq "mounting it again" $W/mntr.log'
check "the daemon closes the ejected volume" '/usr/bin/grep -aq "was ejected; the volume was closed cleanly" $W/mntr.log'
stop_all
check "the volume checks clean" '$BIN/mntr-census $W/vol.img check 2>&1 | grep -q "^check verdict     CLEAN"'
(( fail == 0 )) && print "upgrade-resume: PASS" || print "upgrade-resume: FAIL"
