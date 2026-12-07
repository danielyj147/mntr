import hashlib, os, subprocess, sys

volume_root, model_root = sys.argv[1:3]
IGNORED = {"com.apple.provenance", "com.apple.quarantine"}


def snapshot(root):
    found = {}
    for folder, folders, files in os.walk(root):
        folders[:] = [f for f in folders if not f.startswith(".")]
        for name in files:
            if name.startswith("."):
                continue
            path = os.path.join(folder, name)
            with open(path, "rb") as f:
                digest = hashlib.sha256(f.read()).hexdigest()
            names = [n for n in os.listxattr(path)] if hasattr(os, "listxattr") else subprocess.run(["xattr", path], capture_output=True, text=True).stdout.split()
            attributes = {}
            for attribute in sorted(set(names) - IGNORED):
                value = subprocess.run(["xattr", "-px", attribute, path], capture_output=True, text=True).stdout
                attributes[attribute] = hashlib.sha256(value.encode()).hexdigest()[:12]
            found[os.path.relpath(path, root)] = (os.path.getsize(path), digest, attributes)
    return found


mntr, model = snapshot(volume_root), snapshot(model_root)
problems = [f"{name}: mntr {mntr.get(name)!r:.100} model {model.get(name)!r:.100}" for name in sorted(set(mntr) | set(model)) if mntr.get(name) != model.get(name)]
for problem in problems[:10]:
    print("differs:", problem)
print(f"compared {len(model)} files, {len(problems)} differ")
sys.exit(1 if problems else 0)
