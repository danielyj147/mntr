#!/bin/zsh
set -u
cd "${0:A:h}/../.."
W=$PWD/target/scratch/nfs-rw
N=$PWD/target/dev/release/mntr-nfs
C=$PWD/target/dev/release/mntr-census
PORT=${PORT:-20491}
fixture=${1:-target/fixtures/populated.img}
fail=0
check() { if eval "$2"; then print "ok    $1"; else print "FAIL  $1"; fail=1; fi; }
umount $W/mnt 2>/dev/null; pkill -f "mntr-nfs serve $W/vol.img" 2>/dev/null
rm -rf $W; mkdir -p $W/mnt
cp -c $fixture $W/vol.img
MNTR_NFS_TRACE=1 $N serve $W/vol.img $PORT read-write 2> $W/server.log &
server=$!
until grep -q "serving" $W/server.log 2>/dev/null; do perl -e 'select(undef,undef,undef,0.1)'; done
mount_nfs -o vers=3,tcp,port=$PORT,mountport=$PORT,locallocks,nfc,nordirplus,rsize=1048576,wsize=1048576,readahead=128,dsize=65536 127.0.0.1:/ $W/mnt || { print "mount failed"; kill $server; exit 1; }
M=$W/mnt/mntr-nfs-test
mkdir $M
head -c $((200 << 20)) /dev/urandom > $W/big.src
t=$SECONDS; cp $W/big.src $M/big.bin; print "copy 200 MiB in $((SECONDS - t)) s"
check "200 MiB copy identical" '[ "$(shasum -a 256 < $W/big.src)" = "$(shasum -a 256 < $M/big.bin)" ]'
mkdir $M/many
t=$SECONDS; for i in $(seq -w 1 1000); do print "file $i" > $M/many/f$i.txt; done; print "1000 small creates in $((SECONDS - t)) s"
check "1000 files listed" '[ $(ls $M/many | wc -l) -eq 1000 ]'
mv $M/many/f0001.txt $M/many/renamed.txt
mkdir $M/other; mv $M/many/f0002.txt $M/other/moved.txt
check "rename and move" '[ -f $M/many/renamed.txt ] && [ -f $M/other/moved.txt ] && [ ! -e $M/many/f0001.txt ] && [ "$(cat $M/other/moved.txt)" = "file 0002" ]'
mkdir $M/doomed
python3 -I -c "import sys,os; [open(os.path.join(sys.argv[1], f'd{i:05}.txt'),'w').write('x') for i in range(5000)]" $M/doomed
t=$SECONDS; rm -rf $M/doomed; rc=$?; print "rm -rf of 5000 entries: exit $rc in $((SECONDS - t)) s"
check "rm -rf 5000-entry folder" '[ $rc -eq 0 ] && [ ! -e $M/doomed ]'
stat $M/CaseTest >/dev/null 2>&1; print hi > $M/casetest
check "case-insensitive lookup after a miss" 'stat $M/CaseTest >/dev/null 2>&1'
touch -t 202001020304.05 $M/casetest
check "set modification time" '[ "$(stat -f %Sm -t %Y%m%d%H%M%S $M/casetest)" = "20200102030405" ]'
python3 -I -c "import os,sys; os.truncate(sys.argv[1], 12345)" $M/big.bin
python3 -I - $M/big.bin $W/big.src <<'PY'
import sys
a = open(sys.argv[1], 'rb').read(); b = open(sys.argv[2], 'rb').read(12345)
n = min(len(a), len(b)); first = next((i for i in range(n) if a[i] != b[i]), n)
print("after truncate: length", len(a), "match", a == b, "" if a == b else f"first difference {first}, zeros {a[first:first+16] == bytes(16)}, nfs {a[first:first+8].hex()} source {b[first:first+8].hex()}")
PY
check "truncate to 12345" '[ $(stat -f %z $M/big.bin) -eq 12345 ] && [ "$(shasum < $M/big.bin)" = "$(head -c 12345 $W/big.src | shasum)" ]'
print "special" > "$M/colon: question? star*.txt"; print "unicode" > "$M/Ünïcödé café – 한글 ✓.txt"
check "special-character names" '[ "$(cat "$M/colon: question? star*.txt")" = special ] && [ "$(cat "$M/Ünïcödé café – 한글 ✓.txt")" = unicode ]'
check "extended attribute round trip" 'xattr -w com.example.test hello $M/casetest && [ "$(xattr -p com.example.test $M/casetest)" = hello ]'
TAGS='<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><array><string>Red
6</string></array></plist>'
xattr -w com.apple.metadata:_kMDItemUserTags "$TAGS" $M/casetest
FINDER=5445585474747874010000000000000000000000000000000000000000000000
xattr -wx com.apple.FinderInfo $FINDER $M/casetest
head -c 3000 /dev/urandom > $W/fork.bin
xattr -wx com.apple.ResourceFork "$(xxd -p $W/fork.bin | tr -d '\n')" $M/casetest
xattr_state() { print -r -- "$(xattr -p com.example.test $1)|$(xattr -p com.apple.metadata:_kMDItemUserTags $1)|$(xattr -px com.apple.FinderInfo $1 | tr -d ' \n')|$(xattr -px com.apple.ResourceFork $1 | tr -d ' \n' | shasum)"; }
expected_xattrs="hello|$TAGS|$FINDER|$(xxd -p $W/fork.bin | tr -d '\n' | tr a-f A-F | shasum)"
check "tags, FinderInfo and resource fork" '[ "$(xattr_state $M/casetest)" = "$expected_xattrs" ]'
umount $W/mnt; kill -TERM $server; wait $server
MNTR_NFS_TRACE=1 $N serve $W/vol.img $PORT read-write 2>> $W/server.log &
server=$!
until [ $(grep -c "serving" $W/server.log) -ge 2 ]; do perl -e 'select(undef,undef,undef,0.1)'; done
mount_nfs -o vers=3,tcp,port=$PORT,mountport=$PORT,locallocks,nfc,nordirplus,rsize=1048576,wsize=1048576,readahead=128,dsize=65536 127.0.0.1:/ $W/mnt
check "extended attributes survive a server restart" '[ "$(xattr_state $M/casetest)" = "$expected_xattrs" ]'
xattr -d com.example.test $M/casetest
check "remove one extended attribute" '! xattr -p com.example.test $M/casetest 2>/dev/null && [ -n "$(xattr -p com.apple.metadata:_kMDItemUserTags $M/casetest)" ]'
xattr -w com.example.test hello $M/casetest
print "AppleDouble files: $(find $W/mnt -name '._*' | wc -l | tr -d ' '), .DS_Store files: $(find $W/mnt -name .DS_Store | wc -l | tr -d ' ')"
print "duplicate requests: $(grep -c duplicate $W/server.log)"
for i in 1 2 3 4 5; do umount $W/mnt 2>/dev/null && break; perl -e 'select(undef,undef,undef,1)'; done
mount | grep -q "$W/mnt" && { print "still mounted; forcing"; umount -f $W/mnt; }
kill -TERM $server; wait $server
tail -1 $W/server.log
health=$($C $W/vol.img check 2>&1)
check "dirty flag cleared" 'print -r -- "$health" | grep -q "^dirty flag        false"'
check "checker clean" 'print -r -- "$health" | grep -q "^check verdict     CLEAN"'
check "ntfs-3g reads truncated big.bin" '[ "$(ntfscat -f $W/vol.img /mntr-nfs-test/big.bin | shasum -a 256)" = "$(head -c 12345 $W/big.src | shasum -a 256)" ]'
check "ntfs-3g lists 999 files in many" '[ $(ntfsls -f -p /mntr-nfs-test/many $W/vol.img | grep -c "^f[0-9]") -eq 998 ] || [ $(ntfsls -f -p /mntr-nfs-test/many $W/vol.img | grep -vc "^\.") -eq 999 ]'
dev=$(diskutil image attach --readOnly --noMount $W/vol.img 2>/dev/null | awk '/^\/dev\/disk/{print $1}' | head -1); diskutil mount readOnly $dev >/dev/null 2>&1
apple=$(diskutil info $dev | sed -n 's/^ *Mount Point: *//p')
check "no ._ files on disk" '[ $(ntfsls -f -R $W/vol.img 2>/dev/null | grep -c "^\._\|/\._") -eq 0 ]'
print "named streams written: $(grep -c "procedure 21" $W/server.log) commits"
check "Apple driver reads the result" '[ "$(cat "$apple/mntr-nfs-test/other/moved.txt")" = "file 0002" ] && [ $(ls "$apple/mntr-nfs-test/many" | wc -l) -eq 999 ]'
check "Apple driver sees the extended attribute" '[ "$(xattr -p com.example.test "$apple/mntr-nfs-test/casetest" 2>/dev/null)" = hello ]'
diskutil eject $dev >/dev/null 2>&1
print "verdict: $([ $fail = 0 ] && echo PASS || echo FAIL)"
