#!/bin/zsh
set -eu
cd "${0:A:h}/../.."
F=${1:-$PWD/target/fixtures}
B=${MNTR_BIN:-$PWD/target/dev/release}
T=$B/mntr-testkit
command -v mkntfs >/dev/null || { print "mkntfs not found: install ntfs-3g (Linux: apt install ntfs-3g; macOS: brew install gromgit/fuse/ntfs-3g-mac)"; exit 1; }
command -v ntfscp >/dev/null || { print "ntfscp not found: install ntfs-3g"; exit 1; }
[ -x $T ] || { print "build the test kit first: cargo build --release -p mntr-testkit"; exit 1; }
mkdir -p $F
blank() { rm -f $1; truncate -s $2 $1; mkntfs -F -f -q -c 4096 -s 512 -p 0 -H 0 -S 0 -L $3 $1 >/dev/null; }

blank $F/blank.img 256M BLANK
blank $F/blank-2g.img 2G BENCH

rm -rf $F/flat-3000; mkdir -p $F/flat-3000
python3 -I - $F/flat-3000 <<'PY'
import os, random, sys
folder = sys.argv[1]
random.seed(7)
for i in range(3000):
    style = i % 5
    if style == 0: name = f"file_{i:05d}.txt"
    elif style == 1: name = f"Mixed Case Name {i} ÀÉÎ.dat"
    elif style == 2: name = f"한글파일_{i}.bin"
    elif style == 3: name = f"{'x' * random.randint(1, 120)}_{i}"
    else: name = f"UPPER_{i}.LOG"
    size = random.choice([0, 1, 700, 4096, 5000, 70000, 1_200_000 if i % 97 == 0 else 3000])
    with open(os.path.join(folder, name), "wb") as f:
        f.write(random.randbytes(size))
PY
blank $F/populated.img 512M POP
for name in $F/flat-3000/*(N); do ntfscp -q -f $F/populated.img "$name" "/${name:t}"; done

$T make-fragmented $F/populated.img $F/fragmented.img 4000 >/dev/null
$T make-hibernated $F/populated.img $F/hibernated.img >/dev/null
for image in blank blank-2g populated fragmented hibernated; do
  print "$image.img: $($B/mntr-census $F/$image.img check 2>&1 | grep -m1 -E '^check verdict')"
done
