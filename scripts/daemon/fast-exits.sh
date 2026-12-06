#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/daemon-fast-exits
BIN=$PWD/target/dev/release
fail=0
check() { if eval "$2"; then print "ok    $1"; else print "FAIL  $1"; fail=1; fi; }
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > ${2:-30} )) && return 1; perl -e 'select(undef,undef,undef,0.2)'; done; }
ENVS=(MNTR_IMAGES_ONLY=1 MNTR_DRILLS=1 MNTR_LOG=$W/mntr.log MNTR_STATE_DIR=$W/state MNTR_SETTINGS_DIR=$W/settings MNTR_DESKTOP=0 MNTR_FLUSH_WITHIN_MS=${MNTR_FLUSH_WITHIN_MS:-10000})
cli() { env ${ENVS[@]} $BIN/mntr "$@"; }
start_daemon() { sudo -n env ${ENVS[@]} $BIN/mntr-daemon >/dev/null 2>&1 & ; wait_for "[ -S $W/state/control.sock ]" 10; }
P=/Volumes/POP
mounted() { mount | grep -q "on $P (nfs"; }
on_disk() {
  local source=$W/vol.img
  hdiutil info | grep -q $W/vol.img && source=${dev/disk/rdisk}
  [ "$(sudo -n ntfscat -f $source /$1 2>/dev/null | shasum)" = "$(shasum < $W/$1)" ]
}
fresh() { head -c $((3 << 20)) /dev/urandom > $W/$1; cp $W/$1 $P/$1; }
sudo -n pkill -f "^$BIN/mntr-daemon" 2>/dev/null
for leftover in $(hdiutil info | awk -v dir="$W" '/image-path/ {path=$0} /^\/dev\/disk[0-9]+\t/ {if (index(path, dir)) print $1}' | sort -u); do hdiutil detach $leftover -force >/dev/null 2>&1; done
sudo -n rm -rf $W; mkdir -p $W
cp -c target/fixtures/populated.img $W/vol.img
start_daemon
dev=$(diskutil image attach --noMount $W/vol.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1); id=${dev#/dev/}
diskutil mount $id >/dev/null 2>&1
check "mounted in standard mode with a 10 s window" 'wait_for mounted 30 && cli writes | grep -q "writes: standard"'

fresh not-yet-flushed.bin
perl -e 'select(undef,undef,undef,1)'
check "negative control: without an exit the write is not on the disk yet" '! on_disk not-yet-flushed.bin'
fresh by-mntr-eject.bin
cli eject POP > /dev/null 2>&1
check "mntr eject right after a write saves it" 'wait_for "! hdiutil info | grep -q $W/vol.img" 20 && on_disk by-mntr-eject.bin'

dev=$(diskutil image attach --noMount $W/vol.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1); id=${dev#/dev/}
diskutil mount $id >/dev/null 2>&1
wait_for mounted 30
lines=$(sudo -n wc -l < $W/mntr.log)
fresh by-finder-eject.bin
swift scripts/daemon/unmount.swift $P > /dev/null 2>&1
check "Finder eject right after a write saves it" 'wait_for "tail -n +$((lines + 1)) $W/mntr.log | grep -q \"volume was closed cleanly\"" 20 && on_disk by-finder-eject.bin'

cli mount $id > /dev/null 2>&1
wait_for mounted 30
fresh by-sleep.bin
print "sleep-drill" | nc -U $W/state/control.sock > /dev/null
check "sleep right after a write saves it" 'on_disk by-sleep.bin'
wait_for mounted 30

fresh by-sigterm.bin
sudo -n pkill -TERM -f "^$BIN/mntr-daemon"
check "SIGTERM right after a write saves it" 'wait_for "! pgrep -f \"^$BIN/mntr-daemon\"" 60 && on_disk by-sigterm.bin'

hdiutil detach $dev -force > /dev/null 2>&1
health=$($BIN/mntr-census $W/vol.img check 2>&1)
check "dirty flag clear" 'print -r -- "$health" | grep -q "^dirty flag        false"'
check "checker clean" 'print -r -- "$health" | grep -q "^check verdict     CLEAN"'
(( fail == 0 )) && print "fast-exits: PASS" || print "fast-exits: FAIL"
