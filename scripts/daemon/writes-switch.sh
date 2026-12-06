#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/daemon-writes-switch
BIN=$PWD/target/dev/release
fail=0
check() { if eval "$2"; then print "ok    $1"; else print "FAIL  $1"; fail=1; fi; }
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > ${2:-30} )) && return 1; perl -e 'select(undef,undef,undef,0.2)'; done; }
ENVS=(MNTR_IMAGES_ONLY=1 MNTR_LOG=$W/mntr.log MNTR_STATE_DIR=$W/state MNTR_SETTINGS_DIR=$W/settings MNTR_DESKTOP=0)
cli() { env ${ENVS[@]} $BIN/mntr "$@"; }
as_root() { sudo -n env ${ENVS[@]} $BIN/mntr "$@"; }
start_daemon() { sudo -n env ${ENVS[@]} $BIN/mntr-daemon >/dev/null 2>&1 & ; wait_for "[ -S $W/state/control.sock ]" 10; }
stop_daemon() { sudo -n pkill -TERM -f "^$BIN/mntr-daemon"; wait_for "! pgrep -f \"^$BIN/mntr-daemon\"" 60; }
P=/Volumes/POP
mounted() { mount | grep -q "on $P (nfs"; }
on_disk() { [ "$(sudo -n ntfscat -f ${dev/disk/rdisk} /$1 2>/dev/null | shasum)" = "$(shasum < $W/$1)" ]; }
fresh() { head -c $((3 << 20)) /dev/urandom > $W/$1; cp $W/$1 $P/$1; }
sudo -n pkill -f "^$BIN/mntr-daemon" 2>/dev/null
for leftover in $(hdiutil info | awk -v dir="$W" '/image-path/ {path=$0} /^\/dev\/disk[0-9]+\t/ {if (index(path, dir)) print $1}' | sort -u); do hdiutil detach $leftover -force >/dev/null 2>&1; done
sudo -n rm -rf $W; mkdir -p $W
cp -c target/fixtures/populated.img $W/vol.img
start_daemon
dev=$(diskutil image attach --noMount $W/vol.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1); id=${dev#/dev/}
diskutil mount $id >/dev/null 2>&1
check "mounted, and writes start standard" 'wait_for mounted 30 && cli writes | grep -q "writes: standard"'
fresh standard-1.bin
check "standard: a copied file is not yet on the disk when cp returns" '! on_disk standard-1.bin'
check "standard: it reaches the disk within seconds" 'wait_for "on_disk standard-1.bin" 10'

refused=$(cli writes strict 2>&1)
check "a caller without root cannot change the mode" '[[ $refused == *"needs root"* ]] && cli writes | grep -q "writes: standard"'

as_root writes strict > /dev/null 2>&1
check "sudo mntr writes strict switches the running daemon" 'cli writes | grep -q "writes: strict"'
fresh strict-1.bin
check "strict: a copied file is on the disk when cp returns" 'on_disk strict-1.bin'
check "the choice is saved" '[ "$(cat $W/settings/writes 2>/dev/null)" = strict ]'

stop_daemon
start_daemon
cli mount $id > /dev/null 2>&1
check "after a daemon restart the mode is still strict" 'wait_for mounted 30 && cli writes | grep -q "writes: strict"'
fresh strict-2.bin
check "and the remounted volume is strict" 'on_disk strict-2.bin'

as_root writes standard > /dev/null 2>&1
fresh pending.bin
check "back to standard, a write is pending" '! on_disk pending.bin'
as_root writes strict > /dev/null 2>&1
check "switching to strict puts pending writes on the disk before it returns" 'on_disk pending.bin'

cli eject POP > /dev/null 2>&1
wait_for "! hdiutil info | grep -q $W/vol.img" 20
stop_daemon
health=$($BIN/mntr-census $W/vol.img check 2>&1)
check "dirty flag clear" 'print -r -- "$health" | grep -q "^dirty flag        false"'
check "checker clean" 'print -r -- "$health" | grep -q "^check verdict     CLEAN"'
(( fail == 0 )) && print "writes-switch: PASS" || print "writes-switch: FAIL"
