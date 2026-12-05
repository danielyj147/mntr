#!/bin/zsh
set -u
cd "${0:A:h}/../.."
T=$PWD/target/rwtool/release/mntr-testkit
id=$1; base=$2
step() { print -- "--- $1"; }
apple_mount() { diskutil mount readOnly $id >/dev/null 2>&1; diskutil info $id | sed -n 's/^ *Mount Point: *//p'; }
driver() { mount | grep "^/dev/$id " | sed -E 's/.*\(([a-z0-9]+), .*/\1/'; }
fail=0
unmounted_or_stop() { mount | grep -q "^/dev/$id " && { print "/dev/$id is still mounted; stopping before $1"; exit 1; }; return 0; }
step "unmount the macOS driver"
mount | grep -q "^/dev/$id " && diskutil unmount $id 2>&1 | tail -1
unmounted_or_stop "identity check"
step "identity"
sudo -n $T device-rw /dev/r$id identify-unchanged $base || { print "device is not the volume the copy was taken from, or it changed; stopping"; exit 1; }
step "create with the mntr engine"
unmounted_or_stop "create"
sudo -n env MNTR_RSS_LIMIT_MIB=3072 $T device-rw /dev/r$id create || { print "create step failed; stopping before anything else"; exit 1; }
step "read back through the macOS driver"
point=$(apple_mount); print "mounted at $point by $(driver)"
$T device-rw /dev/r$id verify "$point" || fail=1
apple_sum=$(shasum -a 256 "$point/.ntfs_bridge_rw_test/big.bin" | cut -d' ' -f1)
diskutil unmount $id >/dev/null 2>&1
step "read back through ntfs-3g"
ntfs_sum=$(sudo -n ntfscat -f /dev/$id "/.ntfs_bridge_rw_test/big.bin" | shasum -a 256 | cut -d' ' -f1)
[ -n "$apple_sum" ] && [ "$apple_sum" = "$ntfs_sum" ] && print "ntfs-3g big.bin identical to the macOS read (sha256 ${ntfs_sum[1,12]})" || { print "ntfs-3g big.bin DIFFERS"; fail=1; }
print "ntfs-3g lists $(sudo -n ntfsls -f -p /.ntfs_bridge_rw_test/many /dev/$id | wc -l | tr -d ' ') entries in many/"
step "delete with the mntr engine"
unmounted_or_stop "delete"
sudo -n $T device-rw /dev/r$id identify $base || { print "device identity changed; stopping"; exit 1; }
sudo -n env MNTR_RSS_LIMIT_MIB=3072 $T device-rw /dev/r$id remove $base || fail=1
step "macOS driver after delete"
point=$(apple_mount); print "mounted at $point by $(driver)"
[ -e "$point/.ntfs_bridge_rw_test" ] && { print "folder STILL PRESENT"; fail=1; } || print "folder gone"
print -- "--- verdict: $([ $fail = 0 ] && echo PASS || echo FAIL)"
