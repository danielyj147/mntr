#!/bin/zsh
set -u
cd "${0:A:h}/../.."
device=${1:?usage: device-durability.sh /dev/rdiskNsM [setting ...]  (setting = build:window:phases; build = new, or head for a build in target/scratch/build-head; window = commit or milliseconds; phases = all or small)}
shift
settings=("$@")
(( $# )) || settings=(new:1000:all new:200:all new:50:all new:commit:all)
W=$PWD/target/scratch/device-durability
T=.mntr-bench
port=${PORT:-20515}
source=$PWD/target/scratch/bench/1g.bin
typeset -A builds=(new $PWD/target/dev/release head $PWD/target/scratch/build-head/release)
mount | grep -q "${device/rdisk/disk} \|${device} " && { print "$device is mounted; release it first"; exit 1; }
sudo -n lsof $device ${device/rdisk/disk} 2>/dev/null | grep -q . && { print "$device is open in another process; release it first"; exit 1; }
mkdir -p $W/mnt $W/results
for setting in $settings; do
  build=${setting%%:*}
  [ -x "${builds[$build]:-}/mntr-nfs" ] || { print "no mntr-nfs for build '$build' in ${builds[$build]:-target/scratch/build-head/release}; build it there first"; exit 1; }
done
[ -f $source ] || head -c $((1 << 30)) /dev/urandom > $source
release() {
  local t=$SECONDS
  until umount $W/mnt 2>/dev/null; do
    (( SECONDS - t > 60 )) && { print "could not unmount $W/mnt; the server is left running"; exit 1; }
    perl -e 'select(undef,undef,undef,0.5)'
  done
}
serve() {
  local window=$2
  local extra=()
  [ "$window" != commit ] && extra=(MNTR_FLUSH_WITHIN_MS=$window)
  sudo -n env MNTR_NFS_WARM=0 MNTR_NFS_TRACE=1 MNTR_NFS_EXPORT=/s ${extra[@]} ${builds[$1]}/mntr-nfs serve $device $port read-write 2> $W/server.log &
  server=$!
  until grep -q serving $W/server.log 2>/dev/null; do
    kill -0 $server 2>/dev/null || { print "server did not start:"; grep -v "^name " $W/server.log | tail -3; exit 1; }
    perl -e 'select(undef,undef,undef,0.2)'
  done
  mount_nfs -o vers=3,tcp,port=$port,mountport=$port,locallocks,nfc,nobrowse,rsize=${3:-262144},wsize=524288,readahead=${4:-5},dsize=65536 127.0.0.1:/s $W/mnt
}
stop() { release; sudo -n kill -TERM $server; wait $server; }
flushes() {
  python3 -I - $W/server.log <<'PY'
import re, sys
spans = []
for line in open(sys.argv[1], errors="replace"):
    found = re.match(r"(\d+) flushed levels (\d+) micros (\d+)", line)
    if found and int(found.group(2)):
        spans.append((int(found.group(2)), int(found.group(3))))
if spans:
    per_level = sorted(micros / levels / 1000 for levels, micros in spans)
    print(f"  {len(spans)} flushes, {sum(l for l, _ in spans)} levels, median {per_level[len(per_level) // 2]:.1f} ms per level")
PY
}
commits() {
  python3 -I - $W/server.log <<'PY'
import re, sys
spent = sorted(int(m.group(1)) for m in (re.match(r"\d+ done xid \S+ procedure 21 micros (\d+)", line) for line in open(sys.argv[1], errors="replace")) if m)
if spent:
    print(f"  {len(spent)} COMMITs, {sum(spent) / 1e6:.1f} s inside them, median {spent[len(spent) // 2] / 1000:.1f} ms")
PY
}
for setting in $settings; do
  IFS=: read build window phases <<< $setting
  [ $window = commit ] && rule="on every COMMIT (strict)" || rule="within $window ms"
  print "== $build build, flush $rule"
  serve $build $window
  folder=$W/mnt/$T/$build-$window
  mkdir -p $folder/bench
  python3 -I scripts/bench/workload.py $folder write-big $source
  python3 -I scripts/bench/workload.py $folder small-writes
  [ $phases = all ] && python3 -I scripts/bench/workload.py $folder write-tree
  python3 -I scripts/bench/workload.py $folder remove
  rmdir $folder/bench $folder
  stop
  [ $window != commit ] && python3 -I scripts/bench/durability-lag.py $W/server.log 2>&1 | tail -1 | sed 's/^/  /'
  flushes
  commits
done
if [ "${READS:-1}" = 1 ]; then
  serve new 1000
  mkdir -p $W/mnt/$T/reads
  cp $source $W/mnt/$T/reads/big.bin
  stop
  choices=(new:1048576:1 new:262144:5 new:1048576:1 new:262144:5)
  [ -x ${builds[head]}/mntr-nfs ] && choices=(head:1048576:1 $choices head:1048576:1)
  for choice in $choices; do
    IFS=: read build rsize ahead <<< $choice
    serve $build 1000 $rsize $ahead
    started=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
    cat $W/mnt/$T/reads/big.bin > /dev/null
    ended=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
    prefetched=$(grep -c "^prefetch file" $W/server.log)
    stop
    printf "read 1 GiB cold, %s build, rsize %s readahead %s: %.2f s (%d MiB prefetched by the server)\n" $build $rsize $ahead $(( ended - started )) $prefetched
  done
  serve new 1000
  rm -rf $W/mnt/$T/reads
  stop
fi
rm -f $W/server.log
