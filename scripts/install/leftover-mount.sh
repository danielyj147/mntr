#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/leftover-mount
BIN=$PWD/target/dev/release
SRC=$PWD/target/srcinstall/release
fail=0
check() { if eval "$2"; then print "ok    $1"; else print "FAIL  $1"; fail=1; fi; }
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > ${2:-30} )) && return 1; perl -e 'select(undef,undef,undef,0.2)'; done; }
ENVS=(MNTR_IMAGES_ONLY=1 MNTR_LOG=$W/mntr.log MNTR_STATE_DIR=$W/state MNTR_SETTINGS_DIR=$W/settings)
cli() { env ${ENVS[@]} $BIN/mntr "$@"; }
nfs_pop() { mount | grep -q "^127.0.0.1:/mntr-.* on /Volumes/POP (nfs"; }
identity=$(security find-identity -v -p codesigning 2>/dev/null | awk '/"Apple Development|"Developer ID Application/ {print $2; exit}')
CARGO_TARGET_DIR=$PWD/target/srcinstall cargo build --release --locked -p mntr-control 2>&1 | grep -E "^error" && exit 1
codesign --force --sign "${identity:--}" --identifier com.local.mntr.cli $SRC/mntr 2>/dev/null
codesign --force --sign "${identity:--}" --identifier com.local.mntr.daemon $SRC/mntr-daemon 2>/dev/null
sudo -n pkill -f "^$BIN/mntr-daemon" 2>/dev/null
sudo -n rm -rf $W; mkdir -p $W
cp -c target/fixtures/populated.img $W/vol.img
sudo -n env ${ENVS[@]} $BIN/mntr-daemon >/dev/null 2>&1 &
wait_for "[ -S $W/state/control.sock ] && cli status" 10
dev=$(diskutil image attach --noMount $W/vol.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1)
diskutil mount ${dev#/dev/} >/dev/null 2>&1
check "a test mntr-daemon serves an image" 'wait_for nfs_pop 40'
sudo -n pkill -KILL -f "^$BIN/mntr-daemon"
wait_for "! pgrep -f '^$BIN/mntr-daemon'" 10
check "killing it leaves its mount behind" 'nfs_pop'
said=$(sudo -n env MNTR_STATE_DIR=$W/state MNTR_SETTINGS_DIR=$W/settings $SRC/mntr install --no-wait 2>&1)
check "install unmounts the mount recorded in its state folder" 'print -r -- "$said" | grep -q "^unmounted /Volumes/POP, which mntr-daemon left behind" && ! nfs_pop'
check "the installed daemon is running" 'wait_for "mntr status | grep -q \"mntr-daemon: running\"" 20'
hdiutil detach $dev -force >/dev/null 2>&1
health=$($BIN/mntr-census $W/vol.img check 2>&1)
check "image structurally clean (dirty flag stays: its daemon was killed)" 'print -r -- "$health" | grep -q "^check verdict     CLEAN"'
print "verdict: $([ $fail = 0 ] && echo PASS || echo FAIL)"
