import re
import statistics
import sys
from collections import defaultdict

NAMES = {1: "GETATTR", 2: "SETATTR", 3: "LOOKUP", 4: "ACCESS", 6: "READ", 7: "WRITE", 8: "CREATE", 12: "REMOVE", 14: "RENAME", 17: "READDIRPLUS", 21: "COMMIT"}
wanted = sys.argv[2]
phase = "mount"
spent = defaultdict(list)
events = []
for line in open(sys.argv[1], errors="replace"):
    if line.startswith("name lookup "):
        name = bytes.fromhex(line.split()[2]).decode(errors="replace")
        if name.startswith("mark-"):
            phase = name[5:].rsplit("-", 1)[0]
        continue
    if phase != wanted:
        continue
    call = re.match(r"(\d+) call xid (\S+) program 100003 procedure (\d+)", line)
    if call:
        events.append((int(call.group(1)), "call", int(call.group(3))))
    done = re.match(r"(\d+) done xid \S+ procedure (\d+) micros (\d+)", line)
    if done:
        spent[int(done.group(2))].append(int(done.group(3)))
        events.append((int(done.group(1)), "done", int(done.group(2))))
print(f"{wanted}: server time per procedure (micros)")
for procedure, values in sorted(spent.items(), key=lambda item: -sum(item[1]))[:7]:
    values.sort()
    print(f"   {NAMES.get(procedure, procedure):<12} n {len(values):6}  median {statistics.median(values):7.0f}  p90 {values[len(values) * 9 // 10]:7.0f}  max {values[-1]:8.0f}  over 5 ms {sum(v for v in values if v > 5000) / 1e6:6.2f} s")
idle = []
in_flight = 0
last_done = None
for at, kind, procedure in sorted(events):
    if kind == "call":
        if in_flight == 0 and last_done is not None:
            idle.append((at - last_done[0], last_done[1]))
        in_flight += 1
    else:
        in_flight -= 1
        last_done = (at, procedure)
by_previous = defaultdict(list)
for gap, previous in idle:
    by_previous[previous].append(gap)
total = sum(g for g, _ in idle)
print(f"   idle gaps between a reply and the next call: {len(idle)}, total {total / 1e6:.2f} s, median {statistics.median(g for g, _ in idle) if idle else 0:.0f} us")
for procedure, gaps in sorted(by_previous.items(), key=lambda item: -sum(item[1]))[:6]:
    gaps.sort()
    print(f"      after {NAMES.get(procedure, procedure):<12} n {len(gaps):6}  median {statistics.median(gaps):6.0f}  total {sum(gaps) / 1e6:6.2f} s")
