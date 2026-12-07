#!/bin/zsh
set -u
export MNTR_DESKTOP=0
cd "${0:A:h}/../.."
W=$PWD/target/scratch/daemon-xattrs
BIN=$PWD/target/dev/release
fail=0
check() { if eval "$2"; then print "ok    $1"; else print "FAIL  $1"; fail=1; fi; }
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > ${2:-30} )) && return 1; perl -e 'select(undef,undef,undef,0.2)'; done; }
ENVS=(MNTR_IMAGES_ONLY=1 MNTR_LOG=$W/mntr.log MNTR_STATE_DIR=$W/state MNTR_SETTINGS_DIR=$W/settings)
attach() {
  local dev=$(diskutil image attach --noMount $W/vol.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1)
  diskutil mount ${dev#/dev/} >/dev/null 2>&1
  wait_for "mount | grep -q 'on /Volumes/POP (nfs'" 30
}
remount() {
  env ${ENVS[@]} $BIN/mntr eject POP >/dev/null
  wait_for "! mount | grep -q 'on /Volumes/POP '" 30
  attach
}
sudo -n pkill -f "^$BIN/mntr-daemon" 2>/dev/null
for leftover in $(hdiutil info | awk -v dir="$W" '/image-path/ {path=$0} /^\/dev\/disk[0-9]+[ \t]/ {if (index(path, dir)) print $1}' | sort -u); do hdiutil detach $leftover -force >/dev/null 2>&1; done
sudo -n rm -rf $W; mkdir -p $W
$BIN/mntr-testkit dot-clean target/fixtures/populated.img plant $W/vol.img >/dev/null
sudo -n env ${ENVS[@]} $BIN/mntr-daemon >/dev/null 2>&1 &
wait_for "[ -S $W/state/control.sock ]" 10
attach
D="/Volumes/POP/attributes after listing"
plain=$(find /Volumes/POP -maxdepth 2 -type f ! -name '._*' | head -40 | while read -r f; do [ -z "$(xattr "$f")" ] && { print -r -- "$f"; break; }; done)
[ -n "$plain" ] || { print "no attribute-free file in the fixture"; exit 1; }
mkdir -p "$D"
for f in tagged finder fork; do print "contents of $f" > "$D/$f.txt"; done
mkdir "$D/folder with colour"
xattr -w com.example.colour blue "$D/tagged.txt"
xattr -wx com.apple.FinderInfo "0000000000000000000C000000000000 0000000000000000 0000000000000000" "$D/finder.txt"
head -c 3000 /dev/urandom > $W/fork.bin; cat $W/fork.bin > "$D/fork.txt/..namedfork/rsrc"
xattr -wx com.apple.FinderInfo "0000000000000000000E000000000000 0000000000000000 0000000000000000" "$D/folder with colour"
remount
/bin/ls -l "$D" >/dev/null
check "user attribute visible after a listing" '[ "$(xattr -p com.example.colour "$D/tagged.txt" 2>&1)" = blue ]'
check "Finder colour visible after a listing" 'xattr -px com.apple.FinderInfo "$D/finder.txt" 2>/dev/null | tr -d " \n" | grep -q "^0000000000000000000C"'
check "resource fork visible after a listing" 'cmp -s $W/fork.bin "$D/fork.txt/..namedfork/rsrc"'
check "folder colour visible after a listing" 'xattr -px com.apple.FinderInfo "$D/folder with colour" 2>/dev/null | tr -d " \n" | grep -q "^0000000000000000000E"'
/bin/ls -l "${plain:h}" >/dev/null
check "a file without attributes stays without them, with no '._' entry" '[ -z "$(xattr "$plain")" ] && ! /bin/ls -a "${plain:h}" | grep -qxF "._${plain:t}"'
check "an attribute can be added after a listing to a file that has none" 'xattr -w com.example.colour amber "$plain" && [ "$(xattr -p com.example.colour "$plain" 2>&1)" = amber ] && xattr -d com.example.colour "$plain" && [ -z "$(xattr "$plain" | grep -v "^com.apple.provenance$")" ]'
listed=$(/bin/ls -a "$D" | grep '^\._' | tr '\n' ' ')
sizes_agree=1; for f in tagged.txt finder.txt fork.txt "folder with colour"; do [ "$(stat -f %z "$D/._$f")" = "$(wc -c < "$D/._$f" | tr -d ' ')" ] || sizes_agree=0; done
check "each '._' entry's size equals the bytes macOS reads" '[ $sizes_agree = 1 ]'
check "listings show no '._' entries for attributes kept in NTFS streams" '[ -z "$listed" ]'
xattr -d com.example.colour "$D/tagged.txt"
remount
/bin/ls -l "$D" >/dev/null
check "a removed attribute stays removed" '! xattr "$D/tagged.txt" | grep -q com.example.colour'
xattr -c "$D/tagged.txt"
remount
/bin/ls -l "$D" >/dev/null
print x > $W/cleared.txt; xattr -w com.example.colour red $W/cleared.txt; xattr -c $W/cleared.txt
check "clearing every attribute leaves no user attribute and no '._' entry" '[ -z "$(xattr "$D/tagged.txt" | grep -v "^com.apple.provenance$")" ] && ! /bin/ls -a "$D" | grep -qxF ._tagged.txt'
check "a new file gets no '._' entry" 'print x > "$D/new.txt"; remount; /bin/ls -l "$D" >/dev/null; [ -n "$(xattr $W/fork.bin)" ] && ! /bin/ls -a "$D" | grep -qxF ._new.txt'
check "an attribute added to it after a listing survives a remount" 'xattr -w com.example.colour teal "$D/new.txt" && remount && /bin/ls -l "$D" >/dev/null && [ "$(xattr -p com.example.colour "$D/new.txt" 2>&1)" = teal ]'
print "keep me" > "$D/trash me.txt"; xattr -w com.example.colour green "$D/trash me.txt"
print "pair" > "$D/pair.txt"; xattr -w com.example.colour red "$D/pair.txt"
remount
/bin/ls -la "$D" >/dev/null
trashed=$($BIN/mntr trash "$D/trash me.txt" 2>&1); trash_status=$?
uid_trash="/Volumes/POP/.Trashes/$(id -u)"
check "trash keeps a file's attributes" '[ $trash_status = 0 ] && [ "$(xattr -p com.example.colour "$uid_trash/trash me.txt" 2>&1)" = green ]'
restored=$($BIN/mntr trash --restore "trash me.txt" 2>&1)
check "restore brings the attributes back" '[ "$(xattr -p com.example.colour "$D/trash me.txt" 2>&1)" = green ]'
both=$($BIN/mntr trash "$D/pair.txt" "$D/._pair.txt" 2>&1); both_status=$?
lone=$($BIN/mntr trash "$D/._finder.txt" 2>&1); lone_status=$?
check "a synthesized '._' entry alone is refused, the file keeps its attributes" '[ $lone_status != 0 ] && print -r -- "$lone" | grep -q "not a separate file" && xattr -px com.apple.FinderInfo "$D/finder.txt" | tr -d " \n" | grep -q "^0000000000000000000C"'
check "trashing a file together with its '._' entry succeeds" '[ $both_status = 0 ] && [ "$(xattr -p com.example.colour "$uid_trash/pair.txt" 2>&1)" = red ] && [ ! -e "$D/pair.txt" ]'
P="/Volumes/POP/dot clean test"
real() { [ -e "$1" ] && [ $(stat -f %i "$1") -lt 4611686018427387904 ]; }
check "a planted '._' file is listed as a real file" 'real "$P/._b.mp4"'
$BIN/mntr trash "$P/b.mp4" "$P/._b.mp4" >/dev/null 2>&1; real_status=$?
check "trashing a file with its real '._' file moves both" '[ $real_status = 0 ] && [ ! -e "$P/b.mp4" ] && [ ! -e "$P/._b.mp4" ] && [ -e "$uid_trash/b.mp4" ] && real "$uid_trash/._b.mp4"'
reversed_said=$($BIN/mntr trash "$P/._a clip.mp4" "$P/a clip.mp4" 2>&1); reversed_status=$?; [ $reversed_status = 0 ] || print -r -- "      said: $reversed_said"
check "the same works with the '._' file named first" '[ $reversed_status = 0 ] && [ ! -e "$P/a clip.mp4" ] && [ ! -e "$P/._a clip.mp4" ] && [ -e "$uid_trash/a clip.mp4" ] && real "$uid_trash/._a clip.mp4"'
print "pair two" > "$D/pair two.txt"; xattr -w com.example.colour blue "$D/pair two.txt"
remount
/bin/ls -la "$D" >/dev/null
$BIN/mntr trash "$D/._pair two.txt" "$D/pair two.txt" >/dev/null 2>&1; listed_first=$?
check "a synthesized '._' entry named before its file is skipped, the file keeps its attributes" '[ $listed_first = 0 ] && [ "$(xattr -p com.example.colour "$uid_trash/pair two.txt" 2>&1)" = blue ]'
xattr -w com.example.colour purple "$P/full record.txt" 2>/dev/null; full_status=$?
check "an attribute on a file whose NTFS record is full is accepted" '[ $full_status = 0 ]'
remount
/bin/ls -la "$P" >/dev/null
check "it is kept in a real '._' file and survives a remount" 'real "$P/._full record.txt" && [ "$(xattr -p com.example.colour "$P/full record.txt" 2>&1)" = purple ] && xattr "$P/full record.txt" | grep -qx f00'
xattr -d com.example.colour "$P/full record.txt"
remount
/bin/ls -la "$P" >/dev/null
check "removing it later works too" '! xattr "$P/full record.txt" | grep -q com.example.colour && xattr "$P/full record.txt" | grep -qx f00'
G="$D/grown.txt"; print grown > "$G"
for n in 1000 3000 9000 70000; do xattr -w com.example.n$n "$(head -c $n /dev/zero | tr '\0' q)" "$G"; done
grown_sizes() { for n in 1000 3000 9000 70000; do xattr -p com.example.n$n "$G" 2>/dev/null | tr -d '\n' | wc -c | tr -d ' '; done | tr '\n' ' '; }
check "attributes that grow the '._' file past 4 KiB all read back" '[ "$(grown_sizes)" = "1000 3000 9000 70000 " ]'
xattr -d com.example.n3000 "$G"; xattr -w com.example.late "$(head -c 5000 /dev/zero | tr '\0' z)" "$G"
remount
/bin/ls -la "$D" >/dev/null
check "they survive a remount, with a deletion and a later addition" '[ "$(xattr -p com.example.late "$G" | wc -c | tr -d " ")" = 5001 ] && ! xattr "$G" | grep -q n3000 && [ "$(xattr -p com.example.n70000 "$G" | wc -c | tr -d " ")" = 70001 ]'
M="/Volumes/POP/many tagged"
mkdir -p "$M"
python3 -I - "$M" <<'PY'
import ctypes, os, sys
libc = ctypes.CDLL(None, use_errno=True)
libc.setxattr.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_char_p, ctypes.c_size_t, ctypes.c_uint32, ctypes.c_int]
for i in range(3000):
    path = os.path.join(sys.argv[1], f"clip {i:04d} {'x' * (i % 90)}.mov").encode()
    open(path, "wb").close()
    if i % 3:
        libc.setxattr(path, b"com.example.colour", b"blue", 4, 0, 0)
PY
remount
all=$(/bin/ls -a "$M")
check "3000-file folder lists every file once and no '._' entries" '[ $(print -r -- "$all" | grep -vc "^\.") -eq 3000 ] && [ $(print -r -- "$all" | grep -c "^\._") -eq 0 ] && [ -z "$(print -r -- "$all" | sort | uniq -d)" ]'
check "every file in the big folder shows its attributes" '[ $(cd "$M" && for f in clip*; do xattr "$f" | grep -c com.example.colour; done | grep -c 1) -eq 2000 ]'
env ${ENVS[@]} $BIN/mntr eject POP >/dev/null
sudo -n pkill -TERM -f "^$BIN/mntr-daemon"; perl -e 'select(undef,undef,undef,1)'
health=$($BIN/mntr-census $W/vol.img check 2>&1)
check "volume clean afterwards" 'print -r -- "$health" | grep -q "^check verdict     CLEAN"'
print "verdict: $([ $fail = 0 ] && echo PASS || echo FAIL)"
