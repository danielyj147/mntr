#!/bin/zsh
set -u
cd "${0:A:h}/../.."
B=${1:?usage: dot-clean-verify.sh <backup folder> <volume mount point>}
V=${2:?usage: dot-clean-verify.sh <backup folder> <volume mount point>}
T=$PWD/target/dev/release/mntr-testkit
W=${TMPDIR:-/tmp}/mntr-dot-clean-verify.$$
mkdir -p $W
REF=$W/ref.dmg
hdiutil create -quiet -size 300m -fs ExFAT -volname MNTRREF $REF
point=$(hdiutil attach -nobrowse $REF | awk -F'\t' '/MNTRREF/ {print $NF}')
[ -d "$point" ] || { print "could not mount the reference image"; exit 1; }
python3 -I - $B/dotfiles.zip $V "$point" $T $B/metadata.img <<'PY'
import collections, ctypes, hashlib, os, subprocess, sys, zipfile
backup, volume, reference, testkit, clone = sys.argv[1:6]
libc = ctypes.CDLL(None, use_errno=True)
libc.listxattr.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_size_t, ctypes.c_int]
libc.listxattr.restype = ctypes.c_ssize_t
libc.getxattr.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_void_p, ctypes.c_size_t, ctypes.c_uint32, ctypes.c_int]
libc.getxattr.restype = ctypes.c_ssize_t
NOFOLLOW = 1

def attributes(path):
    raw = path.encode()
    size = libc.listxattr(raw, None, 0, NOFOLLOW)
    if size < 0:
        return None
    names = ctypes.create_string_buffer(size)
    libc.listxattr(raw, names, size, NOFOLLOW)
    found = {}
    for name in names.raw[:size].split(b"\0"):
        if name:
            length = libc.getxattr(raw, name, None, 0, 0, NOFOLLOW)
            value = ctypes.create_string_buffer(max(length, 1))
            libc.getxattr(raw, name, value, length, 0, NOFOLLOW)
            found[name] = value.raw[:length]
    return found

with zipfile.ZipFile(backup) as archive:
    by_folder = collections.defaultdict(list)
    for entry in archive.namelist():
        by_folder[os.path.dirname(entry)].append(entry)
    relative, members = max(by_folder.items(), key=lambda item: len(item[1]))
    folder = os.path.join(volume, relative)
    os.makedirs(os.path.join(reference, "ref"))
    for member in members:
        name = os.path.basename(member)[2:]
        open(os.path.join(reference, "ref", name), "wb").close()
        with open(os.path.join(reference, "ref", "._" + name), "wb") as sidecar:
            sidecar.write(archive.read(member))

same = different = 0
kinds = collections.Counter()
for member in members:
    name = os.path.basename(member)[2:]
    expected = attributes(os.path.join(reference, "ref", name))
    actual = attributes(os.path.join(folder, name))
    if expected is not None and expected == actual:
        same += 1
        kinds.update(n.decode() for n in expected)
    else:
        different += 1
        expected, actual = expected or {}, actual or {}
        for n in set(expected) | set(actual):
            if n not in actual:
                kinds["only in old '._': " + n.decode()] += 1
            elif n not in expected:
                kinds["only on the drive now: " + n.decode()] += 1
            elif expected[n] != actual[n]:
                kinds[f"value differs ({len(expected[n])} vs {len(actual[n])} bytes): " + n.decode()] += 1
print(f"{len(members)} files: macOS on the drive now shows exactly what macOS read from their old '._' files for {same}; different for {different}")
print("attributes compared:", dict(kinds.most_common()))
times = subprocess.run([testkit, "compare-times", clone, volume, folder], capture_output=True, text=True)
print(times.stdout.strip() or "compare-times failed: " + times.stderr.strip().splitlines()[-1][:80].replace(folder, "<folder>"))
sys.exit(0 if different == 0 and times.returncode == 0 else 1)
PY
verdict=$?
hdiutil detach -quiet "$point"; rm -rf $W
print "verdict: $([ $verdict = 0 ] && echo PASS || echo FAIL)"
