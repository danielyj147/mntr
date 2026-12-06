import os
import sys
import time

folder = os.path.join(sys.argv[1], "floor")
os.makedirs(folder, exist_ok=True)
open(os.path.join(folder, "present"), "w").close()
count = int(sys.argv[2]) if len(sys.argv) > 2 else 5000
started = time.perf_counter()
for index in range(count):
    os.path.exists(os.path.join(folder, f"absent-{index}"))
spent = time.perf_counter() - started
print(f"{count} lookups of missing names: {spent:.3f} s, {spent / count * 1e6:.1f} us each")
