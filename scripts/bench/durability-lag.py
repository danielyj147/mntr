import re
import sys

flushes = []
for line in open(sys.argv[1], errors="replace"):
    found = re.match(r"(\d+) flushed levels (\d+) micros (\d+) reason (\w+)", line)
    if found:
        end, levels, micros = int(found.group(1)), int(found.group(2)), int(found.group(3))
        if levels:
            flushes.append((end - micros, end, levels))
lags = [(this[1] - previous[0], this[2]) for previous, this in zip(flushes, flushes[1:])]
if not lags:
    sys.exit("no flushes traced")
worst, levels = max(lags)
durations = sorted((end - start) / 1000 for start, end, _ in flushes)
print(f"{len(flushes)} flushes with work; longest flush {durations[-1]:.0f} ms, median {durations[len(durations) // 2]:.0f} ms")
print(f"worst lag from a write to the end of the flush that made it durable: {worst / 1e6:.2f} s (that flush wrote {levels} levels)")
