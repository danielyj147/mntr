#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/daemon-nfs
BIN=$PWD/target/dev/release
fail=0
check() { if eval "$2"; then print "ok    $1"; else print "FAIL  $1"; fail=1; fi; }
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > ${2:-30} )) && return 1; perl -e 'select(undef,undef,undef,0.2)'; done; }
ENVS=(MNTR_IMAGES_ONLY=1 MNTR_DRILLS=1 MNTR_LOG=$W/mntr.log MNTR_STATE_DIR=$W/state MNTR_SETTINGS_DIR=$W/settings ${MNTR_FLUSH_WITHIN_MS:+MNTR_FLUSH_WITHIN_MS=$MNTR_FLUSH_WITHIN_MS})
start_daemon() { sudo -n env ${ENVS[@]} $BIN/mntr-daemon >/dev/null 2>&1 & ; wait_for "[ -S $W/state/control.sock ]" 10; }
cli() { env ${ENVS[@]} $BIN/mntr "$@"; }
sudo -n pkill -f "^$BIN/mntr-daemon" 2>/dev/null
sudo -n rm -rf $W; mkdir -p $W
cp -c target/fixtures/populated.img $W/vol.img
start_daemon
dev=$(diskutil image attach --noMount $W/vol.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1); id=${dev#/dev/}
diskutil mount $id >/dev/null 2>&1
check "daemon took the volume over NFS" 'wait_for "mount | grep -q \"on /Volumes/POP (nfs\"" 30'
P=/Volumes/POP
print "mount line: $(mount | grep "on $P (" | sed -E 's/^[^ ]+ //')"
check "status shows read-write" 'cli status | grep -E "^POP +$id +read-write +/Volumes/POP"'
mkdir -p $P/e2e && head -c $((50 << 20)) /dev/urandom > $W/src.bin
cp $W/src.bin $P/e2e/data.bin 2>/dev/null
xattr -w com.example.e2e yes $P/e2e/data.bin
check "user writes and reads back" '[ "$(shasum < $P/e2e/data.bin)" = "$(shasum < $W/src.bin)" ] && [ "$(xattr -p com.example.e2e $P/e2e/data.bin)" = yes ]'
check "files appear owned by the console user" '[ "$(stat -f %u $P/e2e/data.bin)" = "$(stat -f %u /dev/console)" ]'
check "the mount belongs to the console user" 'mount | grep "on $P (nfs" | grep -q "mounted by $(stat -f %Su /dev/console)"'
( cd $P/e2e && sleep 8 ) & holder=$!
perl -e 'select(undef,undef,undef,0.5)'
print "      busy eject: $(swift scripts/daemon/unmount.swift $P 2>&1 | tail -1)"
perl -e 'select(undef,undef,undef,3)'
served=$( [ "$(perl -e "alarm 10; exec @ARGV" cat $P/e2e/data.bin | shasum)" = "$(shasum < $W/src.bin)" ] && echo yes || echo no )
listed=$(mount | grep -c "on $P (nfs")
print "      after the refused eject: file served $served, mount listed $listed time(s)"
check "a refused eject leaves the volume mounted and served" '[ $served = yes ] && wait_for "mount | grep -q \"on $P (nfs\"" 5'
wait $holder
sudo -n pkill -9 -f "^$BIN/mntr-daemon"; perl -e 'select(undef,undef,undef,0.5)'
start_daemon
check "mount resumes after the daemon is killed" 'wait_for "[ \"\$(perl -e \"alarm 20; exec @ARGV\" shasum < $P/e2e/data.bin)\" = \"\$(shasum < $W/src.bin)\" ]" 40'
grep -q "resumed" $W/mntr.log && print "      $(grep resumed $W/mntr.log | tail -1 | cut -c31-)"
print "sleep-drill" | nc -U $W/state/control.sock | tr '\n' ' '; print
check "volume back after sleep and wake" 'wait_for "mount | grep -q \"on $P (nfs\"" 30 && [ -f $P/e2e/data.bin ]'
print "      eject through Finder's API: $(swift scripts/daemon/unmount.swift $P 2>&1 | tail -1)"
check "Finder eject closes the session" 'wait_for "grep -q \"was ejected; the volume was closed cleanly\" $W/mntr.log" 15'
check "status shows unmounted" 'wait_for "cli status | grep -E \"^POP +$id +unmounted\"" 10'
cli mount $id | tail -1
check "mntr mount brings it back" 'wait_for "mount | grep -q \"on /Volumes/POP (nfs\"" 30 && [ -f /Volumes/POP/e2e/data.bin ]'
( cd /Volumes/POP && sleep 6 ) & holder=$!
perl -e 'select(undef,undef,undef,0.5)'
sudo -n pkill -TERM -f "^$BIN/mntr-daemon"
check "SIGTERM unmounts and closes the volume" 'wait_for "grep -q \"closed cleanly because mntr-daemon is stopping\" $W/mntr.log" 20 && ! mount | grep -q "on /Volumes/POP ("'
wait $holder 2>/dev/null
start_daemon
cli mount $id | tail -1
check "mounts again after the restart" 'wait_for "mount | grep -q \"on /Volumes/POP (nfs\"" 30'
cli eject POP
check "mntr eject detaches the image" 'wait_for "! hdiutil info | grep -q $W/vol.img" 15'
check "mount point removed" '[ ! -e /Volumes/POP ]'
sudo -n pkill -f "^$BIN/mntr-daemon"
health=$($BIN/mntr-census $W/vol.img check 2>&1)
check "dirty flag clear" 'print -r -- "$health" | grep -q "^dirty flag        false"'
check "checker clean" 'print -r -- "$health" | grep -q "^check verdict     CLEAN"'
check "ntfs-3g reads the written file" '[ "$(ntfscat -f $W/vol.img /e2e/data.bin | shasum)" = "$(shasum < $W/src.bin)" ]'
check "no ._ files on disk" '[ $(ntfsls -f -R $W/vol.img 2>/dev/null | grep -c "^\._\|/\._") -eq 0 ]'
print -- "--- daemon log"
cut -c31- $W/mntr.log
print "verdict: $([ $fail = 0 ] && echo PASS || echo FAIL)"
