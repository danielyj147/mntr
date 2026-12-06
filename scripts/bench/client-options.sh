#!/bin/zsh
set -u
cd "${0:A:h}/../.."
device=${1:?usage: client-options.sh /dev/rdiskNsM <folder inside the volume with videos>}
folder=${2:?}
W=$PWD/target/scratch/client-options
N=${BIN:-$PWD/target/dev/release}/mntr-nfs
mkdir -p $W/mnt
now() { perl -MTime::HiRes=time -e 'printf "%.3f", time'; }
run_config() {
  local label=$1 extra=$2
  sudo -n env SUDO_UID=$(id -u) SUDO_GID=$(id -g) MNTR_NFS_EXPORT=/b MNTR_NFS_TRACE=${TRACE:-0} $N serve $device 20520 2> $W/server.log &
  until grep -q serving $W/server.log 2>/dev/null; do perl -e 'select(undef,undef,undef,0.1)'; done
  mount_nfs -o "vers=3,tcp,port=20520,mountport=20520,locallocks,nfc,rdonly,$extra" 127.0.0.1:/b $W/mnt
  sudo -n purge
  local busiest=$(find $W/mnt/$folder -maxdepth ${DEPTH:-2} -name '*.mp4' 2>/dev/null | sed 's|/[^/]*$||' | sort | uniq -c | sort -rn | head -1 | sed -E 's/^ *[0-9]+ //')
  local videos=("${(@f)$(find "$busiest" -maxdepth 1 -name '*.mp4' -size +2M 2>/dev/null | sort | head -40)}")
  local t=$(now); file -bL --mime-type -- "${videos[@]}" > /dev/null; local typed=$(echo "$(now) - $t" | bc)
  t=$(now); for v in "${videos[@]:0:6}"; do ffmpeg -v error -ss 3 -i "$v" -frames:v 1 -vf scale=320:-1 -y $W/thumb.jpg > /dev/null 2>&1; done; local thumbs=$(echo "$(now) - $t" | bc)
  local biggest=$(ls -S "${videos[@]}" | head -1)
  stat $W/mnt/mark-sequential-1 > /dev/null 2>&1
  t=$(now); dd if="$biggest" of=/dev/null bs=1m count=600 2>/dev/null; local seq=$(echo "$(now) - $t" | bc)
  print "$label: type-detect ${#videos} videos ${typed}s | 6 thumbnails ${thumbs}s | sequential 600 MiB ${seq}s ($(python3 -c "print(round(600/max($seq,0.001)))") MiB/s)"
  rm -f $W/thumb.jpg
  umount $W/mnt; sudo -n pkill -TERM -f "mntr-nfs serve $device"
  until ! pgrep -f "mntr-nfs serve $device" >/dev/null; do perl -e 'select(undef,undef,undef,0.2)'; done
  [ "${TRACE:-0}" = 1 ] && python3 -I scripts/bench/prefetch-fit.py $W/server.log sequential
  rm -f $W/server.log
}
for setting in ${=CONFIGS:-"1048576:4 262144:16 524288:8 131072:32 1048576:4"}; do
  run_config "${setting%%:*} read, ahead ${setting##*:}" "rsize=${setting%%:*},readahead=${setting##*:}"
done
