#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/beside-other-daemons
BIN=$PWD/target/dev/release
fail=0
check() { if eval "$2"; then print "ok    $1"; else print "FAIL  $1"; fail=1; fi; }
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > ${2:-30} )) && return 1; perl -e 'select(undef,undef,undef,0.2)'; done; }
ENVS=(MNTR_IMAGES_ONLY=1 MNTR_LOG=$W/mntr.log MNTR_STATE_DIR=$W/state MNTR_SETTINGS_DIR=$W/settings)
cli() { env ${ENVS[@]} $BIN/mntr "$@"; }
nfs_pop() { mount | grep -q "^127.0.0.1:/mntr-.* on /Volumes/POP (nfs"; }
sudo -n pkill -f "^$BIN/mntr-daemon" 2>/dev/null
sudo -n rm -rf $W; mkdir -p $W
cp -c target/fixtures/populated.img $W/vol.img
sudo -n env ${ENVS[@]} $BIN/mntr-daemon >/dev/null 2>&1 &
wait_for "[ -S $W/state/control.sock ] && cli status" 10
dev=$(diskutil image attach --noMount $W/vol.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1)
diskutil mount ${dev#/dev/} >/dev/null 2>&1
check "a second mntr-daemon serves an image" 'wait_for nfs_pop 40'
said=$(CARGO_TARGET_DIR=$PWD/target/srcinstall MNTR_NO_WAIT=1 ./install.sh 2>&1 | grep -vE "^\s+(Compiling|Finished)")
check "installing mntr leaves the other daemon's volume alone" 'nfs_pop && ! print -r -- "$said" | grep -q "left behind"'
check "and it is still writable" 'print written > /Volumes/POP/after-install && [ "$(cat /Volumes/POP/after-install)" = written ]'
check "the installed daemon is running" '/usr/local/bin/mntr status | grep -q "mntr-daemon: running"'
cli eject POP >/dev/null
sudo -n pkill -TERM -f "^$BIN/mntr-daemon"; wait_for "! pgrep -f '^$BIN/mntr-daemon'" 30
hdiutil detach $dev -force >/dev/null 2>&1
health=$($BIN/mntr-census $W/vol.img check 2>&1)
check "image clean afterwards" 'print -r -- "$health" | grep -q "^check verdict     CLEAN" && print -r -- "$health" | grep -q "^dirty flag        false"'
print "verdict: $([ $fail = 0 ] && echo PASS || echo FAIL)"
