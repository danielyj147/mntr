#!/bin/zsh
cd "${0:A:h}/../.."
export MNTR_RSS_LIMIT_MIB=2048 MNTR_JOBS=${MNTR_JOBS:-4}
bin=${1:-./target/dev/release/mntr-testkit}
pass=0; fail=0
run() {
  local label=$1; shift
  local out=$("$@" 2>&1)
  if print -r -- "$out" | /usr/bin/grep -q "^failures                0"; then pass=$((pass+1)); else fail=$((fail+1)); print -r -- "FAIL $label"; print -r -- "$out" | /usr/bin/grep -v "^fixture" | tail -12; fi
}
for batch in 1 64 200; do
  for w in create-basic create-many remove-many churn name-probe data rename session session-left-dirty recover recover-foreign health-gates; do
    run "batch=$batch $w" env MNTR_BATCH=$batch $bin scenario target/fixtures/populated.img $w
  done
done
run "churn 1200" env MNTR_BATCH=200 $bin scenario target/fixtures/populated.img churn 1200
for batch in 1 64 200; do
  for spec in "create-many 600" "data" "churn 600" "remove-many 400" "large-files"; do
    run "fragmented batch=$batch $spec" env MNTR_BATCH=$batch $bin scenario target/fixtures/fragmented.img ${=spec}
  done
done
print "suite: $pass passed, $fail failed"
