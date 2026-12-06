#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/daemon-dotclean
BIN=$PWD/target/dev/release
F=$PWD/crates/nfs/src/appledouble/fixtures
fail=0
real_dotfiles() { for f in "$1"/._*(N); do [ $(stat -f %i "$f") -lt 4611686018427387904 ] && print -n "${f:t} "; done; }
check() { if eval "$2"; then print "ok    $1"; else print "FAIL  $1"; fail=1; fi; }
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > ${2:-30} )) && return 1; perl -e 'select(undef,undef,undef,0.2)'; done; }
ENVS=(MNTR_IMAGES_ONLY=1 MNTR_LOG=$W/mntr.log MNTR_STATE_DIR=$W/state MNTR_SETTINGS_DIR=$W/settings)
sudo -n pkill -f "^$BIN/mntr-daemon" 2>/dev/null
for leftover in $(hdiutil info | awk -v dir="$W" '/image-path/ {path=$0} /^\/dev\/disk[0-9]+\t/ {if (index(path, dir)) print $1}' | sort -u); do hdiutil detach $leftover -force >/dev/null 2>&1; done
sudo -n rm -rf $W; mkdir -p $W
$BIN/mntr-testkit dot-clean target/fixtures/populated.img plant $W/vol.img
sudo -n env ${ENVS[@]} $BIN/mntr-daemon >/dev/null 2>&1 &
wait_for "[ -S $W/state/control.sock ]" 10
dev=$(diskutil image attach --noMount $W/vol.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1)
diskutil mount ${dev#/dev/} >/dev/null 2>&1
wait_for "mount | grep -q 'on /Volumes/POP (nfs'" 30
D="/Volumes/POP/dot clean test"
check "real '._' files are stored as files before cleaning" '[ "$(real_dotfiles "$D")" = "._a clip.mp4 ._b.mp4 ._orphan.mp4 ._r.mp4 " ]'
modified_before=$(stat -f %m "$D/a clip.mp4")
perl -e 'select(undef,undef,undef,1.2)'
env ${ENVS[@]} $BIN/mntr dot-clean "$D"
check "macOS sees the merged user attribute" '[ "$(xattr -p com.example.colour "$D/a clip.mp4")" = blue ]'
check "macOS sees merged FinderInfo" 'xattr -px com.apple.FinderInfo "$D/b.mp4" | tr -d " \n" | grep -q "^5445585474747874"'
check "modified time of the file unchanged" '[ "$(stat -f %m "$D/a clip.mp4")" = "$modified_before" ]'
check "macOS reads the merged resource fork" '[ "$(wc -c < "$D/r.mp4/..namedfork/rsrc" | tr -d " ")" = 3000 ]'
check "merged '._' files are gone as files, the orphan stays" 'wait_for "[ \"\$(real_dotfiles \"$D\")\" = \"._orphan.mp4 \" ]" 70'
check "subfolder untouched without --recursive" '[ -e "$D/sub/._c.mp4" ]'
env ${ENVS[@]} $BIN/mntr dot-clean --recursive "$D"
check "recursive run cleans the subfolder" '[ -z "$(real_dotfiles "$D/sub")" ] && xattr "$D/sub/c.mp4" | grep -q kMDItemUserTags'
check "file contents untouched" '[ "$(cat "$D/a clip.mp4")" = "video a" ] && [ "$(cat "$D/sub/c.mp4")" = "video c" ]'
env ${ENVS[@]} $BIN/mntr eject POP >/dev/null
sudo -n pkill -TERM -f "^$BIN/mntr-daemon"; perl -e 'select(undef,undef,undef,1)'
health=$($BIN/mntr-census $W/vol.img check 2>&1)
check "volume clean afterwards" 'print -r -- "$health" | grep -q "^check verdict     CLEAN" && print -r -- "$health" | grep -q "^dirty flag        false"'
grep "dot-clean" $W/mntr.log | cut -c31-
print "verdict: $([ $fail = 0 ] && echo PASS || echo FAIL)"
