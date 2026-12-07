#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/edge-tools
BIN=$PWD/target/dev/release
fail=0
check() { if eval "$2" >> $W/details.log 2>&1; then print "ok    $1"; else print "FAIL  $1"; fail=1; fi; }
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > ${2:-30} )) && return 1; perl -e 'select(undef,undef,undef,0.2)'; done; }
ENVS=(MNTR_IMAGES_ONLY=1 MNTR_DESKTOP=0 MNTR_LOG=$W/mntr.log MNTR_STATE_DIR=$W/state MNTR_SETTINGS_DIR=$W/settings MNTR_RSS_LIMIT_MIB=${MNTR_RSS_LIMIT_MIB:-2048})
[ -n "${MNTR_FLUSH_WITHIN_MS:-}" ] && ENVS+=(MNTR_FLUSH_WITHIN_MS=$MNTR_FLUSH_WITHIN_MS)
same_tree() { diff -r "$1" "$2" && python3 -I scripts/edge/same-xattrs.py "$1" "$2"; }
sudo -n pkill -f "^$BIN/mntr-daemon" 2>/dev/null
for leftover in $(hdiutil info | awk -v dir="$W" '/image-path/ {path=$0} /^\/dev\/disk[0-9]+[ \t]/ {if (index(path, dir)) print $1}' | sort -u); do hdiutil detach $leftover -force >/dev/null 2>&1; done
sudo -n rm -rf $W; mkdir -p $W/source
cp -c target/fixtures/blank-2g.img $W/vol.img
label=$($BIN/mntr-census $W/vol.img 2>/dev/null | awk -F'"' '/^label/ {print $2}')
V=/Volumes/$label
cp -R crates scripts $W/source/
print "tagged" > $W/source/tagged.txt; xattr -w com.example.colour blue $W/source/tagged.txt
xattr -w com.apple.metadata:_kMDItemUserTags "$(head -c 3000 /dev/zero | tr '\0' t)" $W/source/tagged.txt
print "fork" > $W/source/fork.txt; head -c 20000 /dev/urandom > $W/source/fork.txt/..namedfork/rsrc
head -c $((40 << 20)) /dev/urandom > $W/source/big.bin
mkdir -p "$W/source/names/한글 폴더"; print x > "$W/source/names/한글 폴더/파일.txt"; print y > "$W/source/names/café.txt"; print z > "$W/source/names/a:b?.txt"
sudo -n env ${ENVS[@]} $BIN/mntr-daemon >/dev/null 2>&1 &
wait_for "[ -S $W/state/control.sock ]" 10
dev=$(diskutil image attach --noMount $W/vol.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1)
diskutil mount ${dev#/dev/} >/dev/null 2>&1
wait_for "mount | grep -q \"on $V (nfs\"" 40 || { print "mntr did not mount the image"; exit 1; }

check "cp -Rp keeps contents and attributes" "cp -Rp $W/source $V/cp && same_tree $W/source $V/cp"
check "ditto keeps contents and attributes" "ditto $W/source $V/ditto && same_tree $W/source $V/ditto"
check "FileManager copy (Finder's engine) keeps contents and attributes" "swift scripts/edge/copy.swift $W/source $V/finder && same_tree $W/source $V/finder"
check "rsync -a copies" "rsync -a $W/source/ $V/rsync/ && diff -r $W/source $V/rsync"
check "a second rsync -a copies no file data" "rsync -ai $W/source/ $V/rsync/ > $W/rsync-again.txt && ! grep -q '^[<>c]' $W/rsync-again.txt"
print "      rsync re-applied permissions to $(grep -c '^\.f\.\.\.p' $W/rsync-again.txt) files (mntr reports every file as 0644)"
check "tar round trip" "tar -cf $V/source.tar -C $W/source . && mkdir $V/untar && tar -xf $V/source.tar -C $V/untar && diff -r $W/source $V/untar"
check "zip and unzip" "(cd $W && zip -qr $V/source.zip source) && mkdir $V/unzip && unzip -q $V/source.zip -d $V/unzip && diff -r $W/source $V/unzip/source"
check "copy back to APFS is identical" "cp -Rp $V/ditto $W/back && same_tree $W/source $W/back"
check "git clone, status clean, fsck" "git clone -q --no-hardlinks $PWD $V/repo && [ -z \"\$(git -C $V/repo status --porcelain)\" ] && git -C $V/repo fsck --no-progress"
check "git commit, gc, status clean" "print change >> $V/repo/README.md && git -C $V/repo -c user.name=t -c user.email=t@example.invalid commit -qam change && git -C $V/repo gc -q && git -C $V/repo fsck --no-progress && [ -z \"\$(git -C $V/repo status --porcelain)\" ]"
check "sqlite rollback journal: 20 transactions, integrity ok" "python3 -I scripts/edge/sqlite-load.py $V/rollback.db delete"
check "sqlite WAL: 20 transactions, integrity ok" "python3 -I scripts/edge/sqlite-load.py $V/wal.db wal"
check "python venv runs" "python3 -m venv $V/venv && $V/venv/bin/python -c 'print(42)' | grep -q 42"
check "npm-style rename-over-existing in a loop" "for i in \$(seq 1 200); do print \$i > $V/state.tmp && mv $V/state.tmp $V/state.json; done && [ \"\$(cat $V/state.json)\" = 200 ]"
check "mv a folder tree within the drive" "mv $V/cp $V/moved && same_tree $W/source $V/moved"
check "rm -rf of a copied tree" "rm -rf $V/moved $V/untar $V/unzip && [ ! -e $V/moved ]"

env ${ENVS[@]} $BIN/mntr eject $label >/dev/null 2>&1
check "eject detaches the image" "wait_for '! hdiutil info | grep -q $W/vol.img' 30"
sudo -n pkill -TERM -f "^$BIN/mntr-daemon"
check "checker clean" "$BIN/mntr-census $W/vol.img check 2>&1 | grep -q '^check verdict     CLEAN'"
check "ntfs-3g reads the copied files identically" "[ \"\$(ntfscat -f $W/vol.img /ditto/big.bin | shasum)\" = \"\$(shasum < $W/source/big.bin)\" ] && [ \"\$(ntfscat -f $W/vol.img /rsync/crates/nfs/src/lib.rs | shasum)\" = \"\$(shasum < $W/source/crates/nfs/src/lib.rs)\" ]"
(( fail == 0 )) && print "tools: PASS" || { print "tools: FAIL (details in $W/details.log)"; }
