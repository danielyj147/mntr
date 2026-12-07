import collections
import os
import sys

VOLUME = sys.argv[1] if len(sys.argv) > 1 else sys.exit(f"usage: {sys.argv[0]} <volume mount point>")
SYNTHESIZED = 1 << 62
SKIP = {".Trashes", "System Volume Information", "$RECYCLE.BIN", ".Spotlight-V100", ".fseventsd"}

counts = collections.Counter()
for here, folders, files in os.walk(VOLUME):
    folders[:] = [f for f in folders if f not in SKIP]
    for name in files + folders:
        if name.startswith("._"):
            counts["real '._' files (not checked)"] += 1
            continue
        path = os.path.join(here, "._" + name)
        try:
            found = os.lstat(path)
        except FileNotFoundError:
            counts["no attributes"] += 1
            continue
        except OSError:
            counts["'._' lookup failed"] += 1
            continue
        if found.st_ino < SYNTHESIZED:
            continue
        try:
            with open(path, "rb") as f:
                read = len(f.read())
        except OSError:
            counts["synthesized, read failed"] += 1
            continue
        counts["synthesized, size matches bytes read" if read == found.st_size else "synthesized, SIZE MISMATCH"] += 1
for label, count in sorted(counts.items()):
    print(f"{count:7d}  {label}")
sys.exit(1 if counts["synthesized, SIZE MISMATCH"] or counts["synthesized, read failed"] or counts["'._' lookup failed"] else 0)
