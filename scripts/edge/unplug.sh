#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/edge-unplug
BIN=$PWD/target/dev/release
fail=0
check() { if eval "$2"; then print "ok    $1"; else print "FAIL  $1"; fail=1; fi; }
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > ${2:-30} )) && return 1; perl -e 'select(undef,undef,undef,0.2)'; done; }
within() { perl -e 'alarm shift; exec @ARGV' "$@"; }
ENVS=(MNTR_IMAGES_ONLY=1 MNTR_LOG=$W/mntr.log MNTR_STATE_DIR=$W/state MNTR_SETTINGS_DIR=$W/settings MNTR_DESKTOP=0 MNTR_RSS_LIMIT_MIB=2048 MNTR_FLUSH_WITHIN_MS=${MNTR_FLUSH_WITHIN_MS:-1000})
cli() { env ${ENVS[@]} $BIN/mntr "$@"; }
attach() { diskutil image attach --noMount $W/vol.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1; }
sudo -n pkill -f "^$BIN/mntr-daemon" 2>/dev/null
for leftover in $(hdiutil info | awk -v dir="$W" '/image-path/ {path=$0} /^\/dev\/disk[0-9]+[ \t]/ {if (index(path, dir)) print $1}' | sort -u); do hdiutil detach $leftover -force >/dev/null 2>&1; done
sudo -n rm -rf $W; mkdir -p $W/source
cp -c target/fixtures/blank-2g.img $W/vol.img
for file in $(seq 1 300); do head -c $(( (RANDOM % 64 + 1) << 10 )) /dev/urandom > $W/source/s$file.bin; done
head -c $((400 << 20)) /dev/urandom > $W/source/big.bin
head -c $((200 << 10)) /dev/urandom > $W/kept.bin
sudo -n env ${ENVS[@]} $BIN/mntr-daemon >/dev/null 2>&1 &
wait_for "[ -S $W/state/control.sock ]" 10
daemon=$(pgrep -f "^$BIN/mntr-daemon" | head -1)
dev=$(attach)
diskutil mount ${dev#/dev/} >/dev/null 2>&1
label=$($BIN/mntr-census $W/vol.img 2>/dev/null | awk -F'"' '/^label/ {print $2}')
P=/Volumes/$label
check "daemon took the volume over NFS" "wait_for 'mount | grep -q \"on $P (nfs\"' 30"
mkdir -p $P/before && cp $W/kept.bin $P/before/kept.bin && xattr -w com.example.colour red $P/before/kept.bin
perl -e 'select(undef,undef,undef,3)'
cp -R $W/source $P/copy 2> $W/cp.err &
copier=$!
python3 -I -c "
import os, sys, time
deadline = time.time() + 120
with open(sys.argv[1], 'wb') as f:
    while time.time() < deadline:
        try:
            f.write(os.urandom(1 << 16)); f.flush(); os.fsync(f.fileno())
        except OSError as e:
            print(e.errno); break
" $P/appending.bin > $W/appender.out 2>&1 &
appender=$!
perl -e "select(undef,undef,undef,${UNPLUG_AFTER:-1.2})"
helper=$(hdiutil info | awk -v image="$W/vol.img" '/image-path/ {hit = index($0, image)} /process ID/ {if (hit) print $4}' | head -1)
sudo -n kill -9 $helper
unplugged=$SECONDS
print "      pulled the image mid-copy by killing its diskimagesiod"
check "the copy stops within 60 s instead of hanging" "wait_for '! kill -0 $copier' 60"
check "an app writing to the drive gets an error within 60 s" "wait_for '! kill -0 $appender' 60"
print "      writer stopped after $((SECONDS - unplugged)) s; copy said: $(head -1 $W/cp.err | sed -E 's|/Volumes/[^:]*|<path>|' | cut -c1-120)"
check "the mount goes away" "wait_for '! mount | grep -q \"on $P (nfs\"' 30"
check "listing the old mount point does not hang" "within 10 /bin/ls $P >/dev/null 2>&1; [ \$? -ne 142 ]"
check "the daemon is still running" 'kill -0 $daemon 2>/dev/null || sudo -n kill -0 $daemon'
check "mntr status answers" 'within 10 env ${ENVS[@]} $BIN/mntr status >/dev/null 2>&1'
check "the daemon logged that the drive vanished" "wait_for 'grep -q \"vanished while mounted\\|disappeared\" $W/mntr.log' 10"
cp -c $W/vol.img $W/at-unplug.img
left=$($BIN/mntr-census $W/at-unplug.img check 2>&1)
print -r -- "$left" | grep -E "^(dirty flag|check verdict)" | sed 's/^/      as unplugged: /'
check "the volume as unplugged checks clean" 'print -r -- "$left" | grep -q "^check verdict     CLEAN"'
check "a file written before the unplug survived" '[ "$(ntfscat -f $W/at-unplug.img /before/kept.bin 2>/dev/null | shasum)" = "$(shasum < $W/kept.bin)" ]'
dev=$(attach)
diskutil mount ${dev#/dev/} >/dev/null 2>&1
check "plugging it back in mounts it again" "wait_for 'mount | grep -q \"on $P (nfs\"' 40"
check "the earlier file and its attribute are intact" '[ "$(shasum < $P/before/kept.bin)" = "$(shasum < $W/kept.bin)" ] && [ "$(xattr -p com.example.colour $P/before/kept.bin 2>&1)" = red ]'
copied=0; for f in $P/copy/s*.bin(N); do cmp -s $f $W/source/${f:t} && copied=$((copied + 1)); done
print "      $copied of 300 small files reached the disk intact before the unplug; $(ls $P/copy 2>/dev/null | wc -l | tr -d ' ') names exist"
check "every small file that exists is either intact or shorter than its source" 'python3 -I -c "
import os, sys
copy, source = sys.argv[1:3]
bad = [n for n in os.listdir(copy) if n.startswith(\"s\") and not open(os.path.join(source, n), \"rb\").read().startswith(open(os.path.join(copy, n), \"rb\").read())]
sys.exit(1 if bad else 0)" $P/copy $W/source 2>/dev/null || [ ! -d $P/copy ]'
print hello > $P/after.txt
check "the drive is writable again" '[ "$(cat $P/after.txt)" = hello ]'
cli eject $label > /dev/null 2>&1
check "eject detaches the image" "wait_for '! hdiutil info | grep -q $W/vol.img' 20"
sudo -n pkill -TERM -f "^$BIN/mntr-daemon"
final=$($BIN/mntr-census $W/vol.img check 2>&1)
check "after replug and eject: dirty flag clear and checker clean" 'print -r -- "$final" | grep -q "^dirty flag        false" && print -r -- "$final" | grep -q "^check verdict     CLEAN"'
(( fail == 0 )) && print "unplug: PASS" || print "unplug: FAIL"
