#!/bin/zsh
set -u
LABEL=com.local.mntr
LOG=/var/log/mntr.log
fail=0
check() { if eval "$2"; then print "ok    $1"; else print "FAIL  $1"; fail=1; fi; }
wait_for() { local t=$SECONDS; until eval "$1" >/dev/null 2>&1; do (( SECONDS - t > ${2:-30} )) && return 1; perl -e 'select(undef,undef,undef,0.2)'; done; }
pid_of_job() { sudo -n launchctl print system/$LABEL 2>/dev/null | awk '$1 == "pid" {print $3}'; }
writable() { mntr status | awk 'NR > 2 && $3 == "read-write"' | wc -l | tr -d ' '; }
first=$(pid_of_job)
[ -n "$first" ] || { print "the installed mntr-daemon is not running"; exit 1; }
before=$(writable)
lines=$(wc -l < $LOG | tr -d ' ')
print "volumes read-write before: $before"
sudo -n launchctl kickstart -k system/$LABEL
check "kickstart -k replaces the process" 'wait_for "[ -n \"\$(pid_of_job)\" ] && [ \"\$(pid_of_job)\" != $first ]" 90'
closed=$(tail -n +$(( lines + 1 )) $LOG | grep -c "closed cleanly because mntr-daemon is stopping")
check "the old process closed every volume cleanly ($closed of $before)" '[ $closed = $before ] && ! tail -n +$(( lines + 1 )) $LOG | grep -q "could not be closed cleanly"'
check "every volume is read-write again" 'wait_for "[ \$(writable) = $before ]" 120'
print "verdict: $([ $fail = 0 ] && echo PASS || echo FAIL)"
