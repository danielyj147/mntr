import re
import sys
from collections import defaultdict

log, wanted = sys.argv[1], sys.argv[2]
phase = "mount"
started = {}
events = []
for line in open(log, errors="replace"):
    if line.startswith("name lookup "):
        name = bytes.fromhex(line.split()[2]).decode(errors="replace")
        if name.startswith("mark-"):
            phase = name[5:].rsplit("-", 1)[0]
        continue
    if phase != wanted:
        continue
    call = re.match(r"(\d+) call xid (\S+) program 100003", line)
    if call:
        started[call.group(2)] = int(call.group(1))
    done = re.match(r"(\d+) done xid (\S+)", line)
    if done and done.group(2) in started:
        events += [(started.pop(done.group(2)), 1), (int(done.group(1)), -1)]
events.sort()
time_at = defaultdict(int)
in_flight, last = 0, events[0][0]
for at, change in events:
    time_at[min(in_flight, 3)] += at - last
    in_flight += change
    last = at
span = (events[-1][0] - events[0][0]) / 1e6
print(f"{wanted}: {span:.3f} s from first call to last reply; time with N requests in the server: " + ", ".join(f"{n}{'+' if n == 3 else ''}: {t / 1e6:.3f} s" for n, t in sorted(time_at.items())))
