#!/bin/zsh
set -u
cd "${0:A:h}/../.."
device=$1
disk=${device%s*}
V=${2:?usage: dot-clean-trial.sh <diskNsM> <volume mount point>}
B=$PWD/target/backups/drive-$(date +%Y-%m-%d)
T=$PWD/target/dev/release/mntr-testkit
P=${TMPDIR:-/tmp}/mntr-dot-clean-trial.$$
LABEL=com.local.mntr
PLIST=/Library/LaunchDaemons/$LABEL.plist
mkdir -p $B $P
step() { print -- "--- $1"; }
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > $2 )) && return 1; perl -e 'select(undef,undef,undef,0.25)'; done; }
mntr_mounted() { mount | grep -q "^127.0.0.1:/mntr-[0-9a-f]*/.* on $V (nfs"; }
stop_daemon() { sudo -n launchctl bootout system/$LABEL >/dev/null 2>&1; wait_for "! pgrep -x mntr-daemon" 90 && wait_for "! mntr_mounted" 30; }
start_daemon() { sudo -n launchctl bootstrap system $PLIST >/dev/null 2>&1; wait_for mntr_mounted 120 && perl -e 'select(undef,undef,undef,5)'; }
finish() { mntr_mounted || start_daemon; rm -rf $P; print -- "--- verdict: $1"; exit $([ $1 = PASS ] && echo 0 || echo 1); }
hidden() { python3 -I -c 'import sys; folder = sys.argv[1]; text = sys.stdin.read().replace(folder, "<folder>"); [text := text.replace(part, "<name>") for part in folder.split("/") if len(part) > 2 and part not in ("Volumes",)]; print(text, end="")' "$folder"; }
now() { perl -MTime::HiRes=time -e 'printf "%.2f", time'; }
reads() { iostat -d -I $disk | tail -1 | awk '{print $2}'; }
listing() {
  local x0=$(reads) t0=$(now)
  /bin/ls -l "$folder" >/dev/null 2>&1
  local t1=$(now) x1=$(reads)
  print "$1 ls -l: $(( t1 - t0 )) s, $(( x1 - x0 )) disk transfers"
}
view() {
  python3 -I - "$folder" > $1 <<'PY'
import ctypes, hashlib, os, sys
folder = sys.argv[1]
libc = ctypes.CDLL(None, use_errno=True)
libc.listxattr.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_size_t, ctypes.c_int]
libc.listxattr.restype = ctypes.c_ssize_t
libc.getxattr.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_void_p, ctypes.c_size_t, ctypes.c_uint32, ctypes.c_int]
libc.getxattr.restype = ctypes.c_ssize_t
def key(text): return hashlib.sha256(text.encode()).hexdigest()[:16]
def attributes(path):
    raw = path.encode()
    size = libc.listxattr(raw, None, 0, 1)
    if size < 0:
        raise OSError(ctypes.get_errno(), "listxattr")
    names = ctypes.create_string_buffer(max(size, 1))
    libc.listxattr(raw, names, size, 1)
    found = []
    for name in sorted(n for n in names.raw[:size].split(b"\0") if n):
        length = libc.getxattr(raw, name, None, 0, 0, 1)
        value = ctypes.create_string_buffer(max(length, 1))
        libc.getxattr(raw, name, value, length, 0, 1)
        found.append((name, value.raw[:length]))
    return found
for name in sorted(os.listdir(folder)):
    if name.startswith("._"):
        continue
    path = os.path.join(folder, name)
    try:
        found = attributes(path)
        digest = hashlib.sha256()
        for attribute, value in found:
            digest.update(attribute + b"\0" + value + b"\0")
        print(key(name), len(found), digest.hexdigest()[:16], os.lstat(path).st_mtime_ns)
    except OSError as e:
        print(key(name), "error", e.errno)
PY
}

folder=""
step "1. stop mntr so the drive is closed cleanly"
stop_daemon || finish FAIL
step "2. metadata clone of the drive"
if [ -e $B/metadata.img ]; then print "reusing today's clone"; else
  sudo -n env MNTR_RSS_LIMIT_MIB=3072 $T clone-metadata /dev/r$device $B/metadata.img || finish FAIL
  sudo -n chown $(id -u):$(id -g) $B/metadata.img
fi
step "3. checker: the drive must match its clone before anything changes"
sudo -n env MNTR_RSS_LIMIT_MIB=4096 $T new-findings /dev/r$device $B/metadata.img || finish FAIL
step "4. install the new build"
scripts/install/install.sh 2>&1 | grep -E "loaded|error" | head -3
wait_for mntr_mounted 120 || finish FAIL
perl -e 'select(undef,undef,undef,5)'
step "5. back up the bytes of every '._' file on the drive"
if [ -e $B/dotfiles.zip ]; then print "reusing today's backup"; else
  python3 -I - $V $B/dotfiles.zip <<'PY' || finish FAIL
import os, sys, zipfile
root, out = sys.argv[1], sys.argv[2]
skip = {".Trashes", "System Volume Information", "$RECYCLE.BIN"}
count = size = 0
with zipfile.ZipFile(out, "x", zipfile.ZIP_DEFLATED) as archive:
    for here, folders, files in os.walk(root):
        folders[:] = [f for f in folders if f not in skip]
        for name in files:
            path = os.path.join(here, name)
            if name.startswith("._") and os.lstat(path).st_ino < 1 << 62:
                data = open(path, "rb").read()
                archive.writestr(os.path.relpath(path, root), data)
                count += 1
                size += len(data)
with zipfile.ZipFile(out) as archive:
    verdict = "ok" if archive.testzip() is None else "CORRUPT"
print(f"{count} '._' files, {size / 1048576:.1f} MiB, archive check {verdict}")
sys.exit(0 if verdict == "ok" else 1)
PY
fi
step "6. pick the folder with the most '._' files"
folder=$(python3 -I - $V <<'PY'
import os, sys
root = sys.argv[1]
skip = {".Trashes", "System Volume Information", "$RECYCLE.BIN"}
best = (0, "")
for here, folders, files in os.walk(root):
    folders[:] = [f for f in folders if f not in skip]
    present = set(files) | set(folders)
    paired = sum(1 for f in files if f.startswith("._") and f[2:] in present and os.lstat(os.path.join(here, f)).st_ino < 1 << 62)
    best = max(best, (paired, here))
print(best[1])
PY
)
[ -d "$folder" ] || finish FAIL
real_dotfiles() { python3 -I -c 'import os, sys; d = sys.argv[1]; print(sum(1 for n in os.listdir(d) if n.startswith("._") and os.lstat(os.path.join(d, n)).st_ino < 1 << 62))' "$folder"; }
print "folder holds $(/bin/ls -a "$folder" | wc -l | tr -d ' ') entries, $(real_dotfiles) of them real '._' files"
step "7. cold listing before"
stop_daemon && start_daemon || finish FAIL
listing cold
listing warm
view $P/before
step "8. dot-clean that folder"
/usr/local/bin/mntr dot-clean "$folder" 2>&1 | hidden
step "9. checker: nothing new on the drive compared with the clone"
stop_daemon || finish FAIL
sudo -n env MNTR_RSS_LIMIT_MIB=4096 $T new-findings /dev/r$device $B/metadata.img
structure=$?
start_daemon || finish FAIL
step "10. cold listing after"
listing cold
listing warm
view $P/after
step "11. what macOS sees"
print "real '._' files left: $(real_dotfiles)"
python3 -I - $P/before $P/after <<'PY'
import sys
before = dict(line.split(" ", 1) for line in open(sys.argv[1]).read().splitlines())
after = dict(line.split(" ", 1) for line in open(sys.argv[2]).read().splitlines())
same = sum(1 for k in before if after.get(k) == before[k])
with_attributes = sum(1 for v in before.values() if not v.startswith("0 ") and not v.startswith("error"))
if not before:
    print("nothing was compared")
    sys.exit(1)
print(f"files {len(before)} before, {len(after)} after; carrying attributes {with_attributes}; identical attributes, values and modified time: {same}; different: {len(before) - same}")
sys.exit(0 if same == len(before) == len(after) else 1)
PY
seen=$?
finish $([ $structure = 0 ] && [ $seen = 0 ] && echo PASS || echo FAIL)
