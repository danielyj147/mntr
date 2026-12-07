import ctypes, ctypes.util, errno, fcntl, hashlib, json, mmap, os, stat, sys, unicodedata

libc = ctypes.CDLL(ctypes.util.find_library("c"), use_errno=True)
libc.setxattr.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_void_p, ctypes.c_size_t, ctypes.c_uint32, ctypes.c_int]
libc.getxattr.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_void_p, ctypes.c_size_t, ctypes.c_uint32, ctypes.c_int]
libc.getxattr.restype = ctypes.c_ssize_t
libc.pathconf.argtypes = [ctypes.c_char_p, ctypes.c_int]
libc.pathconf.restype = ctypes.c_long
PC_CASE_SENSITIVE, PC_CASE_PRESERVING, PC_NAME_MAX = 11, 12, 4
F_FULLFSYNC = 51

root = os.path.join(sys.argv[1], "edge")
results = []


def outcome(name, action):
    try:
        value = action()
        results.append({"case": name, "result": "ok" if value is None else value})
    except OSError as e:
        results.append({"case": name, "result": errno.errorcode.get(e.errno, str(e.errno))})
    except Exception as e:
        results.append({"case": name, "result": f"{type(e).__name__}: {e}"})


def p(*parts):
    return os.path.join(root, *parts)


def write(path, data, flags=os.O_WRONLY | os.O_CREAT | os.O_TRUNC):
    fd = os.open(path, flags, 0o644)
    try:
        os.write(fd, data)
    finally:
        os.close(fd)


def read(path):
    with open(path, "rb") as f:
        return f.read()


def digest(data):
    return hashlib.sha256(data).hexdigest()[:12]


def names(path):
    return sorted(n for n in os.listdir(path) if not n.startswith("._"))


def fresh(name):
    path = p(name)
    os.makedirs(path)
    return path


def setxattr(path, key, value):
    if libc.setxattr(path.encode(), key.encode(), value, len(value), 0, 0) != 0:
        raise OSError(ctypes.get_errno(), key)


def getxattr(path, key):
    size = libc.getxattr(path.encode(), key.encode(), None, 0, 0, 0)
    if size < 0:
        raise OSError(ctypes.get_errno(), key)
    buffer = ctypes.create_string_buffer(size)
    if libc.getxattr(path.encode(), key.encode(), buffer, size, 0, 0) != size:
        raise OSError(ctypes.get_errno(), key)
    return buffer.raw


def case_rename():
    d = fresh("case")
    write(os.path.join(d, "readme.txt"), b"x")
    os.rename(os.path.join(d, "readme.txt"), os.path.join(d, "README.txt"))
    return names(d)


def case_exclusive():
    d = fresh("case-excl")
    write(os.path.join(d, "foo"), b"x")
    fd = os.open(os.path.join(d, "FOO"), os.O_WRONLY | os.O_CREAT | os.O_EXCL)
    os.close(fd)
    return names(d)


def case_lookup():
    d = p("case-excl")
    return read(os.path.join(d, "Foo")).decode()


def case_mkdir():
    d = fresh("case-dir")
    os.mkdir(os.path.join(d, "Docs"))
    os.mkdir(os.path.join(d, "docs"))
    return names(d)


def normalization():
    d = fresh("nfd")
    nfd = unicodedata.normalize("NFD", "café")
    write(os.path.join(d, nfd), b"nfd")
    listed = names(d)
    lookup = read(os.path.join(d, unicodedata.normalize("NFC", "café"))).decode()
    return {"listed_form": ["NFC" if n == unicodedata.normalize("NFC", n) else "NFD" for n in listed], "nfc_lookup": lookup}


def normalization_collision():
    d = p("nfd")
    fd = os.open(os.path.join(d, unicodedata.normalize("NFC", "café")), os.O_WRONLY | os.O_CREAT | os.O_EXCL)
    os.close(fd)
    return len(names(d))


def odd_name(index, name):
    def run():
        d = fresh("odd-%02d" % index)
        write(os.path.join(d, name), name.encode())
        listed = names(d)
        if listed == [name] and read(os.path.join(d, name)).decode() == name:
            return "roundtrip"
        return {"listed": [ascii(n) for n in listed]}
    return run


def long_name(length, char):
    def run():
        d = p("long")
        os.makedirs(d, exist_ok=True)
        name = char * length
        write(os.path.join(d, name), b"x")
        return "created" if name in os.listdir(d) else "created, listed differently"
    return run


def deep_path():
    d = fresh("deep")
    os.chdir(d)
    for level in range(120):
        os.mkdir("level-%03d-abcdefghij" % level)
        os.chdir("level-%03d-abcdefghij" % level)
    write("bottom.txt", b"deep")
    depth = os.getcwd()
    os.chdir(root)
    return {"path_bytes": len(depth.encode()), "readable_by_full_path": read(os.path.join(depth, "bottom.txt")) == b"deep"}


def symlink():
    d = fresh("links")
    write(os.path.join(d, "target"), b"t")
    os.symlink("target", os.path.join(d, "soft"))
    return {"readlink": os.readlink(os.path.join(d, "soft")), "follows": read(os.path.join(d, "soft")) == b"t"}


def hardlink():
    d = p("links")
    os.makedirs(d, exist_ok=True)
    write(os.path.join(d, "one"), b"shared")
    os.link(os.path.join(d, "one"), os.path.join(d, "two"))
    return {"nlink": os.stat(os.path.join(d, "one")).st_nlink, "same_inode": os.stat(os.path.join(d, "one")).st_ino == os.stat(os.path.join(d, "two")).st_ino}


def hardlink_unlink_one():
    os.unlink(p("links", "two"))
    return {"nlink_left": os.stat(p("links", "one")).st_nlink, "content": read(p("links", "one")).decode()}


def chmod():
    path = p("modes")
    write(path, b"m")
    os.chmod(path, 0o600)
    after = stat.S_IMODE(os.stat(path).st_mode)
    os.chmod(path, 0o755)
    return {"after_600": oct(after), "after_755": oct(stat.S_IMODE(os.stat(path).st_mode))}


def chmod_readonly():
    path = p("readonly")
    write(path, b"r")
    os.chmod(path, 0o444)
    mode = oct(stat.S_IMODE(os.stat(path).st_mode))
    try:
        write(path, b"again")
        writable = "write allowed"
    except OSError as e:
        writable = errno.errorcode[e.errno]
    os.chmod(path, 0o644)
    return {"mode": mode, "write_after_444": writable}


def utimes():
    path = p("times")
    write(path, b"t")
    os.utime(path, (1_000_000_000, 1_200_000_000))
    s = os.stat(path)
    return {"atime": int(s.st_atime), "mtime": int(s.st_mtime)}


def utimes_ns():
    path = p("times")
    os.utime(path, ns=(1_500_000_000_123_456_789, 1_500_000_000_987_654_321))
    s = os.stat(path)
    return {"mtime_ns": s.st_mtime_ns}


def utimes_pre_1970():
    path = p("times")
    os.utime(path, (-86400 * 365, -86400 * 365))
    return int(os.stat(path).st_mtime)


def mtime_advances():
    path = p("mtime")
    write(path, b"first")
    os.utime(path, (1_000_000_000, 1_000_000_000))
    write(path, b"later", os.O_WRONLY)
    return os.stat(path).st_mtime > 1_000_000_000


def chflags_hidden():
    path = p("flags")
    write(path, b"f")
    os.chflags(path, stat.UF_HIDDEN)
    hidden = bool(os.stat(path).st_flags & stat.UF_HIDDEN)
    os.chflags(path, 0)
    return {"hidden_set": hidden, "cleared": not os.stat(path).st_flags & stat.UF_HIDDEN}


def chflags_immutable():
    path = p("flags")
    os.chflags(path, stat.UF_IMMUTABLE)
    locked = bool(os.stat(path).st_flags & stat.UF_IMMUTABLE)
    try:
        write(path, b"no", os.O_WRONLY)
        blocked = "write allowed"
    except OSError as e:
        blocked = errno.errorcode[e.errno]
    os.chflags(path, 0)
    return {"set": locked, "write_while_locked": blocked}


def truncate_grow_shrink():
    path = p("trunc")
    write(path, b"a" * 5000)
    os.truncate(path, 10 << 20)
    data = read(path)
    grown = len(data) == 10 << 20 and data[:5000] == b"a" * 5000 and data[5000:].count(0) == len(data) - 5000
    os.truncate(path, 100)
    shrunk = read(path) == b"a" * 100
    os.truncate(path, 0)
    return {"grow_zero_filled": grown, "shrink": shrunk, "zero": os.stat(path).st_size == 0}


def hole_write():
    path = p("hole")
    fd = os.open(path, os.O_RDWR | os.O_CREAT | os.O_TRUNC, 0o644)
    os.pwrite(fd, b"end", 200 << 20)
    os.close(fd)
    with open(path, "rb") as f:
        f.seek(100 << 20)
        middle = f.read(1 << 20)
    return {"size": os.stat(path).st_size, "gap_zero": middle.count(0) == len(middle)}


def rename_over_file():
    d = fresh("over")
    write(os.path.join(d, "new"), b"new")
    write(os.path.join(d, "old"), b"old")
    os.rename(os.path.join(d, "new"), os.path.join(d, "old"))
    return {"names": names(d), "content": read(os.path.join(d, "old")).decode()}


def rename_over_empty_dir():
    d = p("over")
    os.mkdir(os.path.join(d, "a"))
    os.mkdir(os.path.join(d, "b"))
    write(os.path.join(d, "a", "inside"), b"i")
    os.rename(os.path.join(d, "a"), os.path.join(d, "b"))
    return names(os.path.join(d, "b"))


def rename_over_full_dir():
    d = p("over")
    os.mkdir(os.path.join(d, "c"))
    os.rename(os.path.join(d, "c"), os.path.join(d, "b"))


def rename_file_over_dir():
    d = p("over")
    write(os.path.join(d, "f"), b"f")
    os.mkdir(os.path.join(d, "e"))
    os.rename(os.path.join(d, "f"), os.path.join(d, "e"))


def rename_into_self():
    d = p("over")
    os.makedirs(os.path.join(d, "g", "h"))
    os.rename(os.path.join(d, "g"), os.path.join(d, "g", "h", "g"))


def rename_across_dirs():
    d = fresh("across")
    os.makedirs(os.path.join(d, "x", "y"))
    os.makedirs(os.path.join(d, "z"))
    write(os.path.join(d, "x", "y", "file"), b"moved")
    os.rename(os.path.join(d, "x", "y"), os.path.join(d, "z", "y"))
    return read(os.path.join(d, "z", "y", "file")).decode()


def rmdir_nonempty():
    os.rmdir(p("across", "z"))


def mkdir_existing():
    os.mkdir(p("across"))


def open_dir_for_write():
    os.open(p("across"), os.O_WRONLY)


def unlink_open_file():
    d = fresh("open-unlink")
    path = os.path.join(d, "victim")
    write(path, b"still readable")
    fd = os.open(path, os.O_RDONLY)
    os.unlink(path)
    during = names(d)
    content = os.pread(fd, 100, 0)
    os.close(fd)
    import time
    time.sleep(1)
    return {"listed_while_open": len(during), "read_after_unlink": content == b"still readable", "listed_after_close": names(d)}


def append_mode():
    path = p("append")
    write(path, b"one\n")
    for line in (b"two\n", b"three\n"):
        fd = os.open(path, os.O_WRONLY | os.O_APPEND)
        os.write(fd, line)
        os.close(fd)
    return read(path).decode()


def mmap_write():
    path = p("mapped")
    write(path, b"\0" * 65536)
    with open(path, "r+b") as f:
        m = mmap.mmap(f.fileno(), 65536)
        m[100:105] = b"hello"
        m.flush()
        m.close()
    return read(path)[100:105].decode()


def posix_lock():
    path = p("locked")
    write(path, b"l")
    with open(path, "r+b") as f:
        fcntl.lockf(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        fcntl.lockf(f, fcntl.LOCK_UN)


def flock():
    with open(p("locked"), "r+b") as f:
        fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        fcntl.flock(f, fcntl.LOCK_UN)


def fullfsync():
    with open(p("locked"), "r+b") as f:
        fcntl.fcntl(f, F_FULLFSYNC)


def xattr_size(size):
    def run():
        path = p("xattr-%d" % size)
        write(path, b"x")
        value = os.urandom(size)
        setxattr(path, "com.example.blob", value)
        return getxattr(path, "com.example.blob") == value
    return run


def resource_fork():
    path = p("forked")
    write(path, b"data fork")
    value = os.urandom(1 << 20)
    setxattr(path, "com.apple.ResourceFork", value)
    return {"roundtrip": getxattr(path, "com.apple.ResourceFork") == value, "data_intact": read(path) == b"data fork"}


def statvfs_tracks_usage():
    before = os.statvfs(root)
    write(p("space"), os.urandom(64 << 20))
    os.sync()
    after = os.statvfs(root)
    used = (before.f_bavail - after.f_bavail) * after.f_frsize
    return {"total_gib": round(after.f_blocks * after.f_frsize / 2**30, 2), "free_drop_mib": round(used / 2**20)}


def pathconf():
    path = root.encode()
    return {"case_sensitive": libc.pathconf(path, PC_CASE_SENSITIVE), "case_preserving": libc.pathconf(path, PC_CASE_PRESERVING), "name_max": libc.pathconf(path, PC_NAME_MAX)}


def invalid_utf8():
    path = os.path.join(root.encode(), b"bad-\xff-name")
    fd = os.open(path, os.O_WRONLY | os.O_CREAT, 0o644)
    os.close(fd)


def empty_file():
    path = p("empty")
    write(path, b"")
    return {"size": os.stat(path).st_size, "read": read(path) == b""}


def overwrite_middle():
    path = p("middle")
    write(path, b"0123456789" * 1000)
    fd = os.open(path, os.O_WRONLY)
    os.pwrite(fd, b"XYZ", 5000)
    os.close(fd)
    data = read(path)
    return data[4998:5005].decode() + " size %d" % len(data)


os.makedirs(root)
outcome("pathconf", pathconf)
outcome("case-only rename", case_rename)
outcome("create FOO when foo exists (O_EXCL)", case_exclusive)
outcome("open Foo finds foo", case_lookup)
outcome("mkdir docs when Docs exists", case_mkdir)
outcome("NFD name, NFC lookup", normalization)
outcome("create NFC name when NFD exists (O_EXCL)", normalization_collision)
for index, (label, name) in enumerate([("colon", "a:b"), ("asterisk", "a*b"), ("question", "a?b"), ("quote", 'a"b'), ("less-than", "a<b"), ("greater-than", "a>b"), ("pipe", "a|b"), ("backslash", "a\\b"), ("trailing dot", "name."), ("trailing space", "name "), ("leading space", " name"), ("reserved CON", "CON"), ("reserved nul.txt", "nul.txt"), ("reserved COM1", "COM1"), ("emoji", "smile-\U0001F600"), ("CJK", "한글"), ("newline", "a\nb"), ("tab", "a\tb"), ("control 0x01", "a\x01b")]):
    outcome("name: " + label, odd_name(index, name))
outcome("name: 255 ASCII", long_name(255, "a"))
outcome("name: 256 ASCII", long_name(256, "b"))
outcome("name: 128 x e-acute (256 UTF-8 bytes)", long_name(128, "é"))
outcome("name: 85 x Hangul (255 UTF-8 bytes)", long_name(85, "한"))
outcome("name: 64 x emoji (256 UTF-8 bytes, 128 UTF-16)", long_name(64, "\U0001F600"))
outcome("name: invalid UTF-8", invalid_utf8)
outcome("deep path (120 levels)", deep_path)
outcome("symlink", symlink)
outcome("hard link", hardlink)
outcome("unlink one hard link", hardlink_unlink_one)
outcome("chmod", chmod)
outcome("chmod 444 then write", chmod_readonly)
outcome("utimes", utimes)
outcome("utimes nanoseconds", utimes_ns)
outcome("utimes before 1970", utimes_pre_1970)
outcome("mtime advances on write", mtime_advances)
outcome("chflags hidden", chflags_hidden)
outcome("chflags uchg", chflags_immutable)
outcome("truncate grow/shrink", truncate_grow_shrink)
outcome("write at 200 MiB in empty file", hole_write)
outcome("rename file over file", rename_over_file)
outcome("rename dir over empty dir", rename_over_empty_dir)
outcome("rename dir over non-empty dir", rename_over_full_dir)
outcome("rename file over dir", rename_file_over_dir)
outcome("rename dir into itself", rename_into_self)
outcome("rename dir across dirs", rename_across_dirs)
outcome("rmdir non-empty", rmdir_nonempty)
outcome("mkdir existing", mkdir_existing)
outcome("open dir for writing", open_dir_for_write)
outcome("unlink open file", unlink_open_file)
outcome("O_APPEND", append_mode)
outcome("mmap write", mmap_write)
outcome("lockf", posix_lock)
outcome("flock", flock)
outcome("F_FULLFSYNC", fullfsync)
outcome("empty file", empty_file)
outcome("overwrite middle", overwrite_middle)
for size in (1000, 4000, 65536, 300000):
    outcome("xattr %d bytes" % size, xattr_size(size))
outcome("resource fork 1 MiB", resource_fork)
outcome("statvfs tracks usage", statvfs_tracks_usage)
print(json.dumps(results))
