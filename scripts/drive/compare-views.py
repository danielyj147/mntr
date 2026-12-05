import collections
import sys

before = {}
for line in open(sys.argv[1]).read().splitlines():
    key, rest = line.split(" ", 1)
    before[key] = rest
after, kind = {}, {}
for line in open(sys.argv[2]).read().splitlines():
    key, what, rest = line.split(" ", 2)
    after[key], kind[key] = rest, what

outcome = collections.Counter()
for key, old in before.items():
    new = after.get(key)
    if new is None:
        outcome["missing after"] += 1
        continue
    if new == old:
        outcome[f"{kind[key]}: identical"] += 1
        continue
    old_fields, new_fields = old.split(" "), new.split(" ")
    if old_fields[:2] == new_fields[:2]:
        outcome[f"{kind[key]}: same attributes, modified time differs"] += 1
    else:
        outcome[f"{kind[key]}: ATTRIBUTES DIFFER"] += 1
outcome["new after"] = len(set(after) - set(before))
for label, count in sorted(outcome.items()):
    print(f"{count:7d}  {label}")
sys.exit(1 if any("DIFFER" in label or "missing" in label for label in outcome if outcome[label]) else 0)
