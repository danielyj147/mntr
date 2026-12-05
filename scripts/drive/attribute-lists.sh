#!/bin/zsh
cd "${0:A:h}/../.."
export MNTR_RSS_LIMIT_MIB=3072 MNTR_JOBS=4
image=${1:?usage: attribute-lists.sh <metadata image of a real drive> [mntr-testkit]}
bin=${2:-./target/dev/release/mntr-testkit}
for b in 64 1; do
  print "=== copy batch=$b attribute-lists 6"
  MNTR_BATCH=$b $bin scenario $image attribute-lists 6 2>&1 | /usr/bin/grep -v "^fixture"
done
