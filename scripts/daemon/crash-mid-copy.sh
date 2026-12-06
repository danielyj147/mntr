#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/daemon-crash
BIN=$PWD/target/dev/release
fail=0
check() { if eval "$2"; then print "ok    $1"; else print "FAIL  $1"; fail=1; fi; }
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > ${2:-30} )) && return 1; perl -e 'select(undef,undef,undef,0.2)'; done; }
ENVS=(MNTR_IMAGES_ONLY=1 MNTR_LOG=$W/mntr.log MNTR_STATE_DIR=$W/state MNTR_SETTINGS_DIR=$W/settings MNTR_DESKTOP=0 MNTR_FLUSH_WITHIN_MS=${MNTR_FLUSH_WITHIN_MS:-1000})
cli() { env ${ENVS[@]} $BIN/mntr "$@"; }
start_daemon() { sudo -n env ${ENVS[@]} $BIN/mntr-daemon >/dev/null 2>&1 & ; wait_for "[ -S $W/state/control.sock ]" 10; }
sudo -n pkill -f "^$BIN/mntr-daemon" 2>/dev/null
for leftover in $(hdiutil info | awk -v dir="$W" '/image-path/ {path=$0} /^\/dev\/disk[0-9]+\t/ {if (index(path, dir)) print $1}' | sort -u); do hdiutil detach $leftover -force >/dev/null 2>&1; done
sudo -n rm -rf $W; mkdir -p $W/source
cp -c target/fixtures/blank-2g.img $W/vol.img
for folder in $(seq 1 20); do
  mkdir -p $W/source/f$folder
  for file in $(seq 1 40); do head -c $(( (RANDOM % 64 + 1) << 10 )) /dev/urandom > $W/source/f$folder/s$file.bin; done
done
head -c $((150 << 20)) /dev/urandom > $W/source/big.bin
start_daemon
dev=$(diskutil image attach --noMount $W/vol.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1)
diskutil mount ${dev#/dev/} >/dev/null 2>&1
label=$($BIN/mntr-census $W/vol.img 2>/dev/null | awk -F'"' '/^label/ {print $2}')
P=/Volumes/$label
check "daemon took the volume over NFS" "wait_for 'mount | grep -q \"on $P (nfs\"' 30"
mkdir -p $P/before && cp $W/source/f1/s1.bin $P/before/kept.bin
perl -e 'select(undef,undef,undef,2.5)'
cp -R $W/source $P/copy 2>/dev/null &
copier=$!
perl -e "select(undef,undef,undef,${KILL_AFTER:-1.5})"
sudo -n pkill -9 -f "^$BIN/mntr-daemon"
cp -c $W/vol.img $W/at-crash.img
print "      killed the daemon mid-copy"
crash=$($BIN/mntr-census $W/at-crash.img check 2>&1)
print -r -- "$crash" | grep -E "^(dirty flag|check verdict|new findings)" | sed 's/^/      at crash: /'
check "the volume as left by the crash checks clean" 'print -r -- "$crash" | grep -q "^check verdict     CLEAN"'
check "a file synced before the crash survived" '[ "$(ntfscat -f $W/at-crash.img /before/kept.bin 2>/dev/null | shasum)" = "$(shasum < $W/source/f1/s1.bin)" ]'
start_daemon
check "the mount resumes after the crash" "wait_for '[ -f $P/before/kept.bin ]' 40"
wait $copier 2>/dev/null
cli eject $label > /dev/null 2>&1
check "eject detaches the image" "wait_for '! hdiutil info | grep -q $W/vol.img' 20"
sudo -n pkill -TERM -f "^$BIN/mntr-daemon"
final=$($BIN/mntr-census $W/vol.img check 2>&1)
check "after resume and eject: dirty flag clear" 'print -r -- "$final" | grep -q "^dirty flag        false"'
check "after resume and eject: checker clean" 'print -r -- "$final" | grep -q "^check verdict     CLEAN"'
(( fail == 0 )) && print "crash-mid-copy: PASS" || print "crash-mid-copy: FAIL"
