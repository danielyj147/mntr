#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/edge
BIN=$PWD/target/dev/release
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > ${2:-30} )) && return 1; perl -e 'select(undef,undef,undef,0.2)'; done; }
ENVS=(MNTR_IMAGES_ONLY=1 MNTR_DESKTOP=0 MNTR_LOG=$W/mntr.log MNTR_STATE_DIR=$W/state MNTR_SETTINGS_DIR=$W/settings MNTR_RSS_LIMIT_MIB=${MNTR_RSS_LIMIT_MIB:-2048})
sudo -n pkill -f "^$BIN/mntr-daemon" 2>/dev/null
for leftover in $(hdiutil info | awk -v dir="$W" '/image-path/ {path=$0} /^\/dev\/disk[0-9]+[ \t]/ {if (index(path, dir)) print $1}' | sort -u); do hdiutil detach $leftover -force >/dev/null 2>&1; done
sudo -n rm -rf $W; mkdir -p $W
cp -c target/fixtures/blank-2g.img $W/vol.img
label=$($BIN/mntr-census $W/vol.img 2>/dev/null | awk -F'"' '/^label/ {print $2}')
sudo -n env ${ENVS[@]} $BIN/mntr-daemon >/dev/null 2>&1 &
wait_for "[ -S $W/state/control.sock ]" 10
dev=$(diskutil image attach --noMount $W/vol.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1)
diskutil mount ${dev#/dev/} >/dev/null 2>&1
wait_for "mount | grep -q \"on /Volumes/$label (nfs\"" 40 || { print "mntr did not mount the image"; exit 1; }
diskutil image create blank --fs APFS --size 2g --volumeName EDGEAPFS $W/apfs.dmg >/dev/null 2>&1
apfs_dev=$(diskutil image attach $W/apfs.dmg 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1)
wait_for "[ -d /Volumes/EDGEAPFS ]" 20
python3 -I scripts/edge/probe.py /Volumes/EDGEAPFS > $W/apfs.json
python3 -I scripts/edge/probe.py /Volumes/$label > $W/mntr.json
python3 -I - $W/apfs.json $W/mntr.json <<'PY'
import json, sys
apfs, mntr = (json.load(open(f)) for f in sys.argv[1:3])
same = 0
for a, m in zip(apfs, mntr):
    if a["result"] == m["result"]:
        same += 1
        continue
    print(f"DIFF  {a['case']}\n      APFS: {json.dumps(a['result'], ensure_ascii=False)}\n      mntr: {json.dumps(m['result'], ensure_ascii=False)}")
print(f"{same} of {len(apfs)} cases behave like APFS")
PY
env ${ENVS[@]} $BIN/mntr eject $label >/dev/null 2>&1
wait_for "! hdiutil info | grep -q $W/vol.img" 30 || print "eject did not detach the image"
hdiutil detach $apfs_dev >/dev/null 2>&1
sudo -n pkill -TERM -f "^$BIN/mntr-daemon"
print "checker: $($BIN/mntr-census $W/vol.img check 2>&1 | grep -E '^check verdict' | tr -s ' ')"
print "ntfs-3g names in the odd-name folders:"; for d in $(ntfsls -f $W/vol.img -p /edge 2>/dev/null | grep '^odd-' | sort); do print -r -- "  $d: $(ntfsls -f $W/vol.img -p /edge/$d 2>&1 | python3 -I -c 'import sys; print(ascii(sys.stdin.read().strip()))')"; done
