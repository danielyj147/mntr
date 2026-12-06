import sys
from collections import Counter

log, wanted = sys.argv[1], sys.argv[2]
phase, reads, chunks = "", [], []
for line in open(log, errors="replace"):
    words = line.split()
    if line.startswith("name lookup "):
        name = bytes.fromhex(words[2]).decode(errors="replace")
        if name.startswith("mark-"):
            phase = name[5:].rsplit("-", 1)[0]
    elif phase == wanted and line.startswith("read file"):
        reads.append((len(reads) + len(chunks), int(words[4]), int(words[6])))
    elif phase == wanted and line.startswith("prefetch file"):
        chunks.append((len(reads) + len(chunks), int(words[4]), int(words[6])))
inside = straddling = uncovered = 0
for order, offset, count in reads:
    earlier = [(at, size) for when, at, size in chunks if when < order]
    if any(at <= offset and offset + count <= at + size for at, size in earlier):
        inside += 1
    elif any(at < offset + count and offset < at + size for at, size in earlier):
        straddling += 1
    else:
        uncovered += 1
used = sum(1 for _, at, size in chunks if any(at <= o < at + size for _, o, _ in reads))
grid = Counter((at % (1 << 20)) >> 10 for _, at, _ in chunks).most_common(3)
print(f"  {wanted}: {len(reads)} READs: {inside} inside an earlier chunk, {straddling} straddling chunks, {uncovered} not prefetched; {len(chunks)} chunks, {used} overlapped by a READ; chunk start mod 1 MiB (KiB): {grid}")
