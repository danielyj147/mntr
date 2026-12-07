#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/edge-limits
BIN=$PWD/target/dev/release
fail=0
check() { if eval "$2"; then print "ok    $1"; else print "FAIL  $1"; fail=1; fi; }
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > ${2:-30} )) && return 1; perl -e 'select(undef,undef,undef,0.2)'; done; }
now() { perl -MTime::HiRes=time -e 'printf "%.3f", time'; }
since() { perl -e "printf '%.2f', $(now) - $1"; }
ENVS=(MNTR_IMAGES_ONLY=1 MNTR_LOG=$W/mntr.log MNTR_STATE_DIR=$W/state MNTR_SETTINGS_DIR=$W/settings MNTR_DESKTOP=0 MNTR_RSS_LIMIT_MIB=2048)
blank() { rm -f $1; truncate -s $2 $1; mkntfs -F -f -q -c 4096 -s 512 -p 0 -H 0 -S 0 -L $3 $1 >/dev/null; }
sudo -n pkill -f "^$BIN/mntr-daemon" 2>/dev/null
for leftover in $(hdiutil info | awk -v dir="$W" '/image-path/ {path=$0} /^\/dev\/disk[0-9]+[ \t]/ {if (index(path, dir)) print $1}' | sort -u); do hdiutil detach $leftover -force >/dev/null 2>&1; done
sudo -n rm -rf $W; mkdir -p $W/model
sudo -n env ${ENVS[@]} $BIN/mntr-daemon >/dev/null 2>&1 &
wait_for "[ -S $W/state/control.sock ]" 10
mount_image() {
  local dev=$(diskutil image attach --noMount $1 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1)
  diskutil mount ${dev#/dev/} >/dev/null 2>&1
  wait_for "mount | grep -q \"on /Volumes/$2 (nfs\"" 60
}
eject_image() {
  env ${ENVS[@]} $BIN/mntr eject $2 >/dev/null 2>&1
  wait_for "! hdiutil info | grep -q $1" 60
}
clean() { $BIN/mntr-census $1 check 2>&1 | grep -q "^check verdict     CLEAN"; }

print "== a full drive"
cp -c target/fixtures/blank.img $W/full.img
F=/Volumes/BLANK
check "the small image mounts" 'mount_image $W/full.img BLANK'
python3 -I - $F $W/full.json <<'PY'
import errno, hashlib, json, os, sys
root, report = sys.argv[1:3]
written, failure = {}, None
for i in range(1000):
    data = os.urandom(8 << 20)
    path = os.path.join(root, f"fill-{i:03d}.bin")
    try:
        with open(path, "wb") as f:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
        written[os.path.basename(path)] = hashlib.sha256(data).hexdigest()
    except OSError as e:
        failure = errno.errorcode.get(e.errno, str(e.errno))
        break
json.dump({"written": written, "failure": failure}, open(report, "w"))
PY
failure=$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["failure"])' $W/full.json)
print "      $(python3 -I -c 'import json,sys; print(len(json.load(open(sys.argv[1]))["written"]))' $W/full.json) files of 8 MiB fit, then: $failure; free now $(df -m $F | awk 'NR==2 {print $4}') MiB"
check "filling the drive ends with 'No space left on device'" '[ "$failure" = ENOSPC ]'
verify_full() { python3 -I -c '
import hashlib, json, os, sys
root, report = sys.argv[1:3]
written = json.load(open(report))["written"]
bad = [n for n, h in written.items() if hashlib.sha256(open(os.path.join(root, n), "rb").read()).hexdigest() != h]
sys.exit(1 if bad else 0)' $F $W/full.json; }
check "every file finished before that reads back intact" 'verify_full'
xattr -w com.example.colour red $F/fill-000.bin 2> $W/xattr-full.err; print "      attribute on a full drive: $( [ -s $W/xattr-full.err ] && sed -E 's|/Volumes/[^:]*|<file>|' $W/xattr-full.err | head -1 || echo accepted)"
rm -f $F/fill-001.bin $F/fill-002.bin
python3 -I -c 'import json,sys; d=json.load(open(sys.argv[1])); [d["written"].pop(n, None) for n in ("fill-001.bin","fill-002.bin")]; json.dump(d, open(sys.argv[1],"w"))' $W/full.json
head -c $((8 << 20)) /dev/urandom > $W/again.bin
check "deleting files frees space for a new one" 'cp $W/again.bin $F/again.bin && cmp -s $W/again.bin $F/again.bin'
check "the drive ejects" 'eject_image $W/full.img BLANK'
check "the full drive checks clean" 'clean $W/full.img'
check "after a remount every file is intact" 'mount_image $W/full.img BLANK && verify_full && cmp -s $W/again.bin $F/again.bin'
eject_image $W/full.img BLANK

print "== files over 4 GiB"
blank $W/large.img 10G LARGE
L=/Volumes/LARGE
check "a 10 GiB image mounts" 'mount_image $W/large.img LARGE'
t=$(now)
python3 -I - $L $W/model <<'PY'
import os, sys
roots = sys.argv[1:3]
GIB = 1 << 30
block = lambda i: (i.to_bytes(8, "little") * 131072)
for root in roots:
    with open(os.path.join(root, "large.bin"), "wb") as f:
        for i in range((4 * GIB + 200 * (1 << 20)) // (1 << 20)):
            f.write(block(i))
    with open(os.path.join(root, "large.bin"), "r+b") as f:
        f.seek(4 * GIB - 500); f.write(b"A" * 1000)
        f.seek(4 * GIB + 12345); f.write(b"B" * 70000)
        f.truncate(4 * GIB + 7)
    with open(os.path.join(root, "large.bin"), "ab") as f:
        f.write(b"C" * 70000)
    with open(os.path.join(root, "beyond.bin"), "wb") as f:
        f.seek(4 * GIB + 1); f.write(b"D" * 4096)
PY
print "      wrote and edited 4.2 GiB and a file that starts beyond 4 GiB in $(since $t) s"
check "sizes are exact" '[ $(stat -f %z $L/large.bin) = $((4 * 1073741824 + 7 + 70000)) ] && [ $(stat -f %z $L/beyond.bin) = $((4 * 1073741824 + 1 + 4096)) ]'
check "contents match a copy written to APFS" 'cmp -s $L/large.bin $W/model/large.bin && cmp -s $L/beyond.bin $W/model/beyond.bin'
check "the drive ejects" 'eject_image $W/large.img LARGE'
check "the large drive checks clean" 'clean $W/large.img'
check "ntfs-3g reads the same bytes" '[ "$(ntfscat -f $W/large.img /large.bin | shasum)" = "$(shasum < $W/model/large.bin)" ]'
check "after a remount the contents still match" 'mount_image $W/large.img LARGE && cmp -s $L/large.bin $W/model/large.bin && cmp -s $L/beyond.bin $W/model/beyond.bin'
eject_image $W/large.img LARGE
rm -f $W/large.img $W/model/*.bin

print "== a folder with 20,000 entries"
cp -c target/fixtures/blank-2g.img $W/many.img
M=/Volumes/BENCH/many
check "the image mounts" 'mount_image $W/many.img BENCH'
mkdir -p $M
t=$(now)
python3 -I -c '
import os, sys
for i in range(20000):
    name = f"entry-{i:05d}" if i % 4 else f"항목 {i:05d} é.txt"
    os.close(os.open(os.path.join(sys.argv[1], name), os.O_CREAT | os.O_WRONLY, 0o644))' $M
print "      created 20,000 files in $(since $t) s"
listing_ok() { local all=$(/bin/ls -f $M); [ $(print -r -- "$all" | grep -vc '^\.\{1,2\}$') -eq 20000 ] && [ -z "$(print -r -- "$all" | sort | uniq -d)" ]; }
check "the folder lists 20,000 names, none twice" 'listing_ok'
eject_image $W/many.img BENCH
check "it checks clean" 'clean $W/many.img'
mount_image $W/many.img BENCH
t=$(now); /bin/ls -l $M > /dev/null; print "      cold ls -l of 20,000 entries: $(since $t) s"
check "after a remount it still lists 20,000 names, none twice" 'listing_ok'
check "200 random names are found" 'python3 -I -c "
import os, random, sys
random.seed(3)
for i in random.sample(range(20000), 200):
    os.stat(os.path.join(sys.argv[1], f\"entry-{i:05d}\" if i % 4 else f\"항목 {i:05d} é.txt\"))" $M'
check "renaming 2,000 keeps the count" 'python3 -I -c "
import os, sys
for i in range(1, 8000, 4):
    os.rename(os.path.join(sys.argv[1], f\"entry-{i:05d}\"), os.path.join(sys.argv[1], f\"renamed-{i:05d}\"))" $M && listing_ok'
t=$(now)
check "rm -rf removes it" 'rm -rf $M && [ ! -e $M ]'
print "      removed in $(since $t) s"
check "the drive ejects" 'eject_image $W/many.img BENCH'
check "it checks clean at the end" 'clean $W/many.img'

rss=$(ps -o rss= -p $(pgrep -f "^$BIN/mntr-daemon" | head -1) 2>/dev/null | tr -d ' ')
print "      daemon resident memory at the end: $(( ${rss:-0} / 1024 )) MiB"
sudo -n pkill -TERM -f "^$BIN/mntr-daemon"
(( fail == 0 )) && print "limits: PASS" || print "limits: FAIL"
