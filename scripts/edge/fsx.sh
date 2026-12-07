#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/edge-fsx
BIN=$PWD/target/dev/release
IMAGE=${IMAGE:-target/fixtures/blank-2g.img}
SEEDS=${SEEDS:-"1 2 3"}
BATCHES=${BATCHES:-4}
OPERATIONS=${OPERATIONS:-800}
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > ${2:-30} )) && return 1; perl -e 'select(undef,undef,undef,0.2)'; done; }
ENVS=(MNTR_IMAGES_ONLY=1 MNTR_DESKTOP=0 MNTR_LOG=$W/mntr.log MNTR_STATE_DIR=$W/state MNTR_SETTINGS_DIR=$W/settings MNTR_RSS_LIMIT_MIB=${MNTR_RSS_LIMIT_MIB:-2048})
[ -n "${MNTR_FLUSH_WITHIN_MS:-}" ] && ENVS+=(MNTR_FLUSH_WITHIN_MS=$MNTR_FLUSH_WITHIN_MS)
sudo -n pkill -f "^$BIN/mntr-daemon" 2>/dev/null
for leftover in $(hdiutil info | awk -v dir="$W" '/image-path/ {path=$0} /^\/dev\/disk[0-9]+[ \t]/ {if (index(path, dir)) print $1}' | sort -u); do hdiutil detach $leftover -force >/dev/null 2>&1; done
sudo -n rm -rf $W; mkdir -p $W/model
cp -c $IMAGE $W/vol.img
label=$($BIN/mntr-census $W/vol.img 2>/dev/null | awk -F'"' '/^label/ {print $2}')
V=/Volumes/$label
sudo -n env ${ENVS[@]} $BIN/mntr-daemon >/dev/null 2>&1 &
wait_for "[ -S $W/state/control.sock ]" 10
attach() {
  local dev=$(diskutil image attach --noMount $W/vol.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1)
  diskutil mount ${dev#/dev/} >/dev/null 2>&1
  wait_for "mount | grep -q \"on $V (nfs\"" 40
}
eject() {
  env ${ENVS[@]} $BIN/mntr eject $label >/dev/null 2>&1
  wait_for "! hdiutil info | grep -q $W/vol.img" 30
}
attach || { print "mntr did not mount the image"; exit 1; }
fail=0
for seed in ${=SEEDS}; do
  for batch in $(seq 1 $BATCHES); do
    if ! python3 -I scripts/edge/fsx.py $V/fsx-$seed $W/model/fsx-$seed $((seed * 1000 + batch)) $OPERATIONS > $W/batch.json 2> $W/batch.err; then
      print "seed $seed batch $batch: $(tail -1 $W/batch.err)"; fail=1; break 2
    fi
    eject || { print "seed $seed batch $batch: eject did not finish"; fail=1; break 2; }
    verdict=$($BIN/mntr-census $W/vol.img check 2>&1 | grep -E '^check verdict' | tr -s ' ')
    [ "$verdict" = "check verdict CLEAN" ] || { print "seed $seed batch $batch: checker says $verdict"; fail=1; break 2; }
    attach || { print "seed $seed batch $batch: remount failed"; fail=1; break 2; }
    if ! python3 -I scripts/edge/same-content.py $V/fsx-$seed $W/model/fsx-$seed > $W/compare.txt; then
      print "seed $seed batch $batch after remount:"; cat $W/compare.txt; fail=1; break 2
    fi
    print "seed $seed batch $batch: $(python3 -I -c 'import json,sys; d=json.load(open(sys.argv[1])); print(sum(d["counts"].values()), "operations")' $W/batch.json), $(tail -1 $W/compare.txt), checker clean"
  done
done
rss=$(ps -o rss= -p $(pgrep -f "^$BIN/mntr-daemon" | head -1) 2>/dev/null | tr -d ' ')
print "daemon resident memory: $(( ${rss:-0} / 1024 )) MiB, open files: $(sudo -n lsof -p $(pgrep -f "^$BIN/mntr-daemon" | head -1) 2>/dev/null | wc -l | tr -d ' ')"
eject
sudo -n pkill -TERM -f "^$BIN/mntr-daemon"
(( fail == 0 )) && print "fsx: PASS" || print "fsx: FAIL"
