import os, subprocess, sys

def attributes(path):
    names = subprocess.run(["xattr", path], capture_output=True, text=True).stdout.split()
    values = {}
    for name in names:
        if name in ("com.apple.provenance", "com.apple.quarantine"):
            continue
        values[name] = subprocess.run(["xattr", "-px", name, path], capture_output=True, text=True).stdout
    return values

def fork_size(path):
    try:
        return os.path.getsize(path + "/..namedfork/rsrc")
    except OSError:
        return 0


left, right = sys.argv[1:3]
different = []
for folder, _, files in os.walk(left):
    for name in files:
        a = os.path.join(folder, name)
        b = os.path.join(right, os.path.relpath(a, left))
        if attributes(a) != attributes(b):
            different.append(os.path.relpath(a, left))
        if fork_size(a) != fork_size(b):
            different.append(os.path.relpath(a, left) + " (resource fork)")
for item in different[:10]:
    print("attributes differ:", item)
sys.exit(1 if different else 0)
