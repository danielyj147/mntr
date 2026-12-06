import re
import sys
from collections import defaultdict

NAMES = {1: "GETATTR", 2: "SETATTR", 3: "LOOKUP", 4: "ACCESS", 6: "READ", 7: "WRITE", 8: "CREATE", 9: "MKDIR", 12: "REMOVE", 13: "RMDIR", 14: "RENAME", 16: "READDIR", 17: "READDIRPLUS", 18: "FSSTAT", 19: "FSINFO", 20: "PATHCONF", 21: "COMMIT"}

phase = "mount"
order = [phase]
calls = defaultdict(lambda: defaultdict(int))
micros = defaultdict(lambda: defaultdict(int))
first = {}
last = {}
for line in open(sys.argv[1], errors="replace"):
    if line.startswith("name lookup "):
        name = bytes.fromhex(line.split()[2]).decode(errors="replace")
        if name.startswith("mark-"):
            phase = name[5:].rsplit("-", 1)[0]
            order.append(phase)
        continue
    done = re.match(r"(\d+) done xid \S+ procedure (\d+) micros (\d+)", line)
    if done:
        at, procedure, spent = int(done.group(1)), int(done.group(2)), int(done.group(3))
        calls[phase][procedure] += 1
        micros[phase][procedure] += spent
        first.setdefault(phase, at)
        last[phase] = at
for phase in order:
    if phase not in calls:
        continue
    total_calls = sum(calls[phase].values())
    busy = sum(micros[phase].values()) / 1e6
    print(f"{phase}: {total_calls} calls, server busy {busy:.2f} s over {(last[phase] - first[phase]) / 1e6:.2f} s")
    for procedure, spent in sorted(micros[phase].items(), key=lambda item: -item[1])[:6]:
        count = calls[phase][procedure]
        print(f"   {NAMES.get(procedure, procedure):<12} {count:6} calls {spent / 1e6:7.2f} s  avg {spent / count / 1000:7.3f} ms")
