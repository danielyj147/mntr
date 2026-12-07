import errno, hashlib, json, os, random, sys

volume_root, model_root, seed, operations = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4])
rng = random.Random(seed)
NAMES = [f"file-{i:02d}" for i in range(16)] + [f"sub/file-{i:02d}" for i in range(8)] + ["한글 파일", "café.bin", "a:b?.dat"]
LARGEST = 6 << 20
counts = {}


def both(relative):
    return os.path.join(volume_root, relative), os.path.join(model_root, relative)


def pattern(length):
    block = rng.randbytes(min(length, 65536)) if length else b""
    return (block * (length // max(len(block), 1) + 1))[:length]


def apply(action, relative, *arguments):
    outcomes = []
    for path in both(relative):
        try:
            outcomes.append(("ok", action(path, *arguments)))
        except OSError as e:
            outcomes.append(("error", errno.errorcode.get(e.errno, str(e.errno))))
    if outcomes[0] != outcomes[1]:
        raise SystemExit(f"seed {seed}: {action.__name__} {relative!r} {arguments!r:.80} differs: mntr {outcomes[0]!r:.120} model {outcomes[1]!r:.120}")
    counts[action.__name__] = counts.get(action.__name__, 0) + 1


def write(path, offset, data):
    fd = os.open(path, os.O_RDWR | os.O_CREAT, 0o644)
    try:
        os.pwrite(fd, data, offset)
    finally:
        os.close(fd)


def append(path, data):
    fd = os.open(path, os.O_WRONLY | os.O_APPEND | os.O_CREAT, 0o644)
    try:
        os.write(fd, data)
    finally:
        os.close(fd)


def truncate(path, size):
    os.truncate(path, size)


def read(path, offset, length):
    with open(path, "rb") as f:
        f.seek(offset)
        return hashlib.sha256(f.read(length)).hexdigest()


def unlink(path):
    os.unlink(path)


def rename(path, target):
    os.rename(path, target_path(path, target))


def target_path(path, target):
    root = volume_root if path.startswith(volume_root) else model_root
    return os.path.join(root, target)


def setxattr(path, name, value):
    import ctypes, ctypes.util
    libc = ctypes.CDLL(ctypes.util.find_library("c"), use_errno=True)
    if libc.setxattr(path.encode(), name.encode(), value, len(value), 0, 0) != 0:
        raise OSError(ctypes.get_errno(), name)


def removexattr(path, name):
    import ctypes, ctypes.util
    libc = ctypes.CDLL(ctypes.util.find_library("c"), use_errno=True)
    if libc.removexattr(path.encode(), name.encode(), 0) != 0:
        raise OSError(ctypes.get_errno(), name)


def readxattrs(path):
    import ctypes, ctypes.util
    libc = ctypes.CDLL(ctypes.util.find_library("c"), use_errno=True)
    names = ctypes.create_string_buffer(65536)
    length = libc.listxattr(path.encode(), names, len(names), 0)
    if length < 0:
        raise OSError(ctypes.get_errno(), "listxattr")
    found = {}
    for name in sorted(n.decode() for n in names.raw[:length].split(b"\0") if n):
        if name in ("com.apple.provenance", "com.apple.quarantine"):
            continue
        value = ctypes.create_string_buffer(1 << 20)
        got = libc.getxattr(path.encode(), name.encode(), value, len(value), 0, 0)
        if got < 0:
            raise OSError(ctypes.get_errno(), name)
        found[name] = hashlib.sha256(value.raw[:got]).hexdigest()[:12]
    return found


def size(path):
    return os.stat(path).st_size


def fsync(path):
    fd = os.open(path, os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


for directory in (volume_root, model_root):
    os.makedirs(os.path.join(directory, "sub"), exist_ok=True)

for step in range(operations):
    relative = rng.choice(NAMES)
    roll = rng.random()
    current = os.path.getsize(os.path.join(model_root, relative)) if os.path.exists(os.path.join(model_root, relative)) else 0
    if roll < 0.30:
        offset = rng.choice([0, current, rng.randrange(0, max(current, 1) + 65536), rng.randrange(0, LARGEST)])
        length = rng.choice([1, 511, 4096, 4097, rng.randrange(1, 300000)])
        apply(write, relative, min(offset, LARGEST), pattern(length))
    elif roll < 0.40:
        apply(append, relative, pattern(rng.randrange(1, 70000)))
    elif roll < 0.50:
        apply(truncate, relative, rng.choice([0, current // 2, current + rng.randrange(1, 200000), rng.randrange(0, LARGEST)]))
    elif roll < 0.68:
        apply(read, relative, rng.randrange(0, max(current, 1)), rng.choice([1, 4096, 1 << 20]))
    elif roll < 0.73:
        apply(unlink, relative)
    elif roll < 0.80:
        apply(rename, relative, rng.choice(NAMES))
    elif roll < 0.88:
        name = rng.choice(["com.example.small", "com.example.medium", "com.apple.metadata:_kMDItemUserTags", "com.apple.ResourceFork"])
        smallest = 286 if name == "com.apple.ResourceFork" else 1
        apply(setxattr, relative, name, pattern(max(smallest, rng.choice([3, 900, 5000, 40000]))))
    elif roll < 0.92:
        apply(removexattr, relative, rng.choice(["com.example.small", "com.example.medium", "com.apple.ResourceFork"]))
    elif roll < 0.94:
        apply(readxattrs, relative)
    elif roll < 0.97:
        apply(size, relative)
    else:
        apply(fsync, relative)

print(json.dumps({"seed": seed, "operations": operations, "counts": counts}))
