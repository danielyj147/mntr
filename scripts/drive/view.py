import ctypes, hashlib, os, sys
root = sys.argv[1]
kinds = len(sys.argv) > 2 and sys.argv[2] == "--kinds"
skip = {".Trashes", "System Volume Information", "$RECYCLE.BIN", ".Spotlight-V100", ".fseventsd", ".TemporaryItems", ".DocumentRevisions-V100"}
libc = ctypes.CDLL(None, use_errno=True)
libc.listxattr.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_size_t, ctypes.c_int]
libc.listxattr.restype = ctypes.c_ssize_t
libc.getxattr.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_void_p, ctypes.c_size_t, ctypes.c_uint32, ctypes.c_int]
libc.getxattr.restype = ctypes.c_ssize_t
def key(text): return hashlib.sha256(text.encode()).hexdigest()[:16]
def attributes(path):
    raw = path.encode()
    size = libc.listxattr(raw, None, 0, 1)
    if size < 0:
        raise OSError(ctypes.get_errno(), "listxattr")
    names = ctypes.create_string_buffer(max(size, 1))
    libc.listxattr(raw, names, size, 1)
    found = []
    for name in sorted(n for n in names.raw[:size].split(b"\0") if n):
        length = libc.getxattr(raw, name, None, 0, 0, 1)
        value = ctypes.create_string_buffer(max(length, 1))
        libc.getxattr(raw, name, value, length, 0, 1)
        found.append((name, value.raw[:length]))
    return found
for here, folders, files in os.walk(root):
    folders[:] = [f for f in folders if f not in skip]
    for name in sorted(files + folders):
        if name.startswith("._"):
            continue
        path = os.path.join(here, name)
        try:
            found = attributes(path)
            digest = hashlib.sha256()
            for attribute, value in found:
                digest.update(attribute + b"\0" + value + b"\0")
            kind = (" folder" if os.path.isdir(path) else " file") if kinds else ""
            print(key(os.path.relpath(path, root)) + kind, len(found), digest.hexdigest()[:16], os.lstat(path).st_mtime_ns)
        except OSError as e:
            print(key(os.path.relpath(path, root)), "error", e.errno)
