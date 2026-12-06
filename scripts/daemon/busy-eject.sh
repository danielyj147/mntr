#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/daemon-busy
BIN=${BIN:-$PWD/target/dev/release}
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > ${2:-30} )) && return 1; perl -e 'select(undef,undef,undef,0.2)'; done; }
ENVS=(MNTR_IMAGES_ONLY=1 MNTR_LOG=$W/mntr.log MNTR_STATE_DIR=$W/state MNTR_SETTINGS_DIR=$W/settings MNTR_DESKTOP=0)
sudo -n pkill -f "^$BIN/mntr-daemon" 2>/dev/null
sudo -n rm -rf $W; mkdir -p $W
cp -c target/fixtures/populated.img $W/vol.img
sudo -n env ${ENVS[@]} $BIN/mntr-daemon >/dev/null 2>&1 &
wait_for "[ -S $W/state/control.sock ]" 10
dev=$(diskutil image attach --noMount $W/vol.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1)
diskutil mount ${dev#/dev/} >/dev/null 2>&1
wait_for "mount | grep -q \"on /Volumes/POP (nfs\"" 30
mkdir -p /Volumes/POP/e2e
( cd /Volumes/POP/e2e && sleep 8 ) & holder=$!
perl -e 'select(undef,undef,undef,0.5)'
print "holder cwd: $(lsof -a -p $(pgrep -P $holder sleep 2>/dev/null || print $holder) -d cwd -Fn 2>/dev/null | grep '^n' | sed 's|^n||')"
print "umount without force: $(umount /Volumes/POP 2>&1 || true)"
print "Finder-style eject: $(swift scripts/daemon/unmount.swift /Volumes/POP 2>&1 | tail -1)"
wait $holder
env ${ENVS[@]} $BIN/mntr eject POP >/dev/null 2>&1
sudo -n pkill -TERM -f "^$BIN/mntr-daemon"
wait_for "! hdiutil info | grep -q $W/vol.img" 20 || hdiutil detach $dev -force >/dev/null 2>&1
