import os
import random
import sys
import time

volume, phase = sys.argv[1], sys.argv[2]
source = sys.argv[3] if len(sys.argv) > 3 else ""
root = os.path.join(volume, "bench")
tree = os.path.join(root, "tree")


def timed(label, action):
    started = time.perf_counter()
    detail = action()
    print(f"{label:<34} {time.perf_counter() - started:8.2f} s  {detail}", flush=True)


def tree_files():
    rng = random.Random(7)
    for folder in range(40):
        for index in range(50):
            yield os.path.join(tree, f"folder-{folder:02}", f"file-{index:03}.bin"), rng.choice([2, 8, 24, 64, 200, 900]) * 1024


def write_tree():
    payload = os.urandom(1 << 20)
    count = total = 0
    for path, size in tree_files():
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "wb") as f:
            f.write(payload[:size])
        count += 1
        total += size
    return f"{count} files, {total >> 20} MiB"


def read_tree():
    count = total = 0
    for path, _ in tree_files():
        with open(path, "rb") as f:
            total += len(f.read())
        count += 1
    return f"{count} files, {total >> 20} MiB"


def stat_tree():
    count = 0
    for here, folders, files in os.walk(tree):
        for name in folders + files:
            os.lstat(os.path.join(here, name))
            count += 1
    return f"{count} entries"


def copy_big():
    with open(source, "rb") as src, open(os.path.join(root, "big.bin"), "wb") as dst:
        while chunk := src.read(8 << 20):
            dst.write(chunk)
    return f"{os.path.getsize(source) >> 20} MiB"


def read_big():
    total = 0
    with open(os.path.join(root, "big.bin"), "rb") as f:
        while chunk := f.read(8 << 20):
            total += len(chunk)
    return f"{total >> 20} MiB"


def small_writes():
    folder = os.path.join(root, "small")
    os.makedirs(folder, exist_ok=True)
    payload = os.urandom(4096)
    for index in range(1000):
        with open(os.path.join(folder, f"f{index:04}"), "wb") as f:
            f.write(payload)
    return "1000 x 4 KiB"


def renames():
    folder = os.path.join(tree, "folder-00")
    names = sorted(name for name in os.listdir(folder) if not name.startswith("._"))
    for name in names:
        os.rename(os.path.join(folder, name), os.path.join(folder, "renamed-" + name))
    return f"{len(names)} renames"


def remove_all():
    count = 0
    for here, folders, files in os.walk(root, topdown=False):
        for name in files:
            if not name.startswith("._"):
                os.unlink(os.path.join(here, name))
                count += 1
        for name in folders:
            os.rmdir(os.path.join(here, name))
            count += 1
    return f"{count} entries"


phases = {
    "write-big": ("write 1 GiB file", copy_big),
    "read-big": ("read 1 GiB file (cold)", read_big),
    "small-writes": ("create 1000 x 4 KiB files", small_writes),
    "write-tree": ("write 2000-file tree", write_tree),
    "read-tree": ("read 2000-file tree (cold)", read_tree),
    "stat-tree": ("stat 2000-file tree (cold)", stat_tree),
    "renames": ("rename 50 files", renames),
    "remove": ("remove everything", remove_all),
}
os.makedirs(root, exist_ok=True)
os.path.exists(os.path.join(volume, f"mark-{phase}-{time.time_ns()}"))
label, action = phases[phase]
timed(label, action)
