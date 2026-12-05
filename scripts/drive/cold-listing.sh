#!/bin/zsh
set -u
cd "${0:A:h}/../.."
device=$1
count=${2:-8}
disk=${device%s*}
V=${3:?usage: cold-listing.sh <diskNsM> <folders> <volume mount point>}
LABEL=com.local.mntr
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > $2 )) && return 1; perl -e 'select(undef,undef,undef,0.25)'; done; }
mntr_mounted() { mount | grep -q "^127.0.0.1:/mntr-[0-9a-f]*/.* on $V (nfs"; }
now() { perl -MTime::HiRes=time -e 'printf "%.3f", time'; }
reads() { iostat -d -I $disk | tail -1 | awk '{print $2}'; }
wait_for mntr_mounted 120 || { print "$V is not mounted by mntr"; exit 1; }
folders=("${(@f)$(python3 -I - $V $count <<'PY'
import os, sys
root, count = sys.argv[1], int(sys.argv[2])
skip = {".Trashes", "System Volume Information", "$RECYCLE.BIN"}
sizes = []
for here, folders, files in os.walk(root):
    folders[:] = [f for f in folders if f not in skip]
    sizes.append((len(folders) + len(files), here))
for size, here in sorted(sizes, reverse=True)[:count]:
    print(here)
PY
)}")
sudo -n launchctl bootout system/$LABEL >/dev/null 2>&1
wait_for "! pgrep -x mntr-daemon" 90 && wait_for "! mntr_mounted" 30
sudo -n dd if=/dev/r$device of=/dev/null bs=1m count=1024 iseek=$(( (RANDOM % 1000 + 1000) * 1024 )) 2>/dev/null
log_lines=$(wc -l < /var/log/mntr.log | tr -d ' ')
started=$(now)
sudo -n launchctl bootstrap system /Library/LaunchDaemons/$LABEL.plist
wait_for mntr_mounted 120
printf "mounted %.1f s after start\n" $(( $(now) - started ))
if [ "${WAIT_WARM:-1}" = 1 ]; then
  wait_for "tail -n +$(( log_lines + 1 )) /var/log/mntr.log | grep -q warm" 300
  tail -n +$(( log_lines + 1 )) /var/log/mntr.log | grep warm | cut -c31-
else
  perl -e 'select(undef,undef,undef,5)'
fi
total=0
for folder in $folders; do
  x0=$(reads); t0=$(now)
  /bin/ls -l "$folder" >/dev/null 2>&1
  t1=$(now); x1=$(reads)
  entries=$(/bin/ls -a "$folder" 2>/dev/null | wc -l | tr -d ' ')
  printf "%6d entries   cold ls -l %5.2f s   %4d disk transfers\n" $entries $(( t1 - t0 )) $(( x1 - x0 ))
  total=$(( total + t1 - t0 ))
done
printf "total %.2f s over %d folders\n" $total ${#folders}
