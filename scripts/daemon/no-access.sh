#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/daemon-access
BIN=$PWD/target/dev/release
fail=0
check() { if eval "$2"; then print "ok    $1"; else print "FAIL  $1"; fail=1; fi; }
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > ${2:-30} )) && return 1; perl -e 'select(undef,undef,undef,0.2)'; done; }
ENVS=(MNTR_IMAGES_ONLY=1 MNTR_LOG=$W/mntr.log MNTR_STATE_DIR=$W/state MNTR_SETTINGS_DIR=$W/settings MNTR_ACCESS_FILE=$W/access MNTR_DESKTOP=0)
cli() { env ${ENVS[@]} $BIN/mntr "$@"; }
start_daemon() { sudo -n env ${ENVS[@]} $BIN/mntr-daemon >/dev/null 2>&1 & daemon=$!; wait_for "[ -S $W/state/control.sock ] && cli status" 10; }
stop_daemon() { sudo -n pkill -TERM -f "^$BIN/mntr-daemon"; wait_for "! pgrep -f '^$BIN/mntr-daemon'" 30; }
mounted_as() { mount | grep " on /Volumes/POP (" | sed -E 's/.*\(([a-z]+).*/\1/'; }
sudo -n pkill -f "^$BIN/mntr-daemon" 2>/dev/null
for leftover in $(hdiutil info | awk -v dir="$W" '/image-path/ {path=$0} /^\/dev\/disk[0-9]+\t/ {if (index(path, dir)) print $1}' | sort -u); do hdiutil detach $leftover -force >/dev/null 2>&1; done
sudo -n rm -rf $W; mkdir -p $W
cp -c target/fixtures/populated.img $W/vol.img
print missing > $W/access
start_daemon
dev=$(diskutil image attach --noMount $W/vol.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1)
diskutil mount ${dev#/dev/} >/dev/null 2>&1
check "without Full Disk Access the drive goes to macOS, read-only" 'wait_for "[ \"\$(mounted_as)\" = ntfs ]" 30 && mount | grep " on /Volumes/POP (" | grep -q read-only'
check "status says why" 'wait_for "cli status | grep -E \"^POP \" | grep -q \"Full Disk Access\"" 10'
check "status tells how to fix it" 'cli status | grep -q "mntr access --wait"'
check "mntr access reports it" '[ "$(cli access)" = "Full Disk Access: missing" ]'
cli access --wait > $W/waited 2>&1 &
waiter=$!
check "mntr access --wait guides and waits" 'wait_for "grep -q \"Full Disk Access is opening now\" $W/waited" 10 && kill -0 $waiter'
print granted > $W/access
check "after the grant mntr takes the drive over by itself" 'wait_for "[ \"\$(mounted_as)\" = nfs ]" 40'
check "read-write" 'cli status | grep -E "^POP " | grep -q read-write && touch /Volumes/POP/written-after-grant'
check "mntr access --wait finishes" 'wait_for "! kill -0 $waiter" 10 && grep -q "granted" $W/waited'
check "the log tells the story" 'grep -q "Full Disk Access: missing" $W/mntr.log && grep -q "taking over NTFS drives" $W/mntr.log'
cli eject POP >/dev/null
wait_for "[ -z \"\$(mounted_as)\" ]" 30
stop_daemon
print missing > $W/access
start_daemon
dev=$(diskutil image attach --noMount $W/vol.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1)
diskutil mount ${dev#/dev/} >/dev/null 2>&1
check "after a restart without access the drive goes to macOS again" 'wait_for "[ \"\$(mounted_as)\" = ntfs ]" 30'
stop_daemon
print granted > $W/access
start_daemon
check "a restart after the grant takes over what macOS mounted meanwhile" 'wait_for "[ \"\$(mounted_as)\" = nfs ]" 40'
cli eject POP >/dev/null
wait_for "[ -z \"\$(mounted_as)\" ]" 30
stop_daemon
print missing > $W/access
start_daemon
dev=$(diskutil image attach --noMount $W/vol.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1)
diskutil mount ${dev#/dev/} >/dev/null 2>&1
wait_for "[ \"\$(mounted_as)\" = ntfs ]" 30
print granted-to-new-processes > $W/access
wait $daemon
exited=$?
check "a grant that only new processes see makes mntr-daemon exit cleanly so launchd restarts it" '[ $exited = 0 ] && grep -q "restarting mntr-daemon so it applies" $W/mntr.log'
start_daemon
check "the restarted mntr-daemon takes the drive over" 'wait_for "[ \"\$(mounted_as)\" = nfs ]" 40'
cli eject POP >/dev/null
stop_daemon
hdiutil detach $dev -force >/dev/null 2>&1
health=$($BIN/mntr-census $W/vol.img check 2>&1)
check "volume clean afterwards" 'print -r -- "$health" | grep -q "^check verdict     CLEAN" && print -r -- "$health" | grep -q "^dirty flag        false"'
print "verdict: $([ $fail = 0 ] && echo PASS || echo FAIL)"
