import re
import sys
from collections import defaultdict

count = defaultdict(int)
spent = defaultdict(int)
levels = defaultdict(int)
worst = defaultdict(int)
for line in open(sys.argv[1], errors="replace"):
    found = re.match(r"\d+ flushed levels (\d+) micros (\d+) reason (\w+)", line)
    if found:
        reason = found.group(3)
        count[reason] += 1
        levels[reason] += int(found.group(1))
        spent[reason] += int(found.group(2))
        worst[reason] = max(worst[reason], int(found.group(2)))
for reason in count:
    print(f"   flushes {reason:<10} {count[reason]:5}  levels {levels[reason]:6}  total {spent[reason] / 1e6:6.2f} s  worst {worst[reason] / 1000:7.1f} ms")
