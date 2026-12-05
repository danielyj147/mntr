import os, sys, random, subprocess

root = sys.argv[1]
rng = random.Random(20261203)
def blob(n): return bytes(rng.getrandbits(8) for _ in range(n)) if n < 65536 else os.urandom(n)

crowd = os.path.join(root, "crowd")
os.makedirs(crowd)
for i in range(3000):
    with open(os.path.join(crowd, f"{'x' * (i % 40)}file-{i:05}.txt"), "wb") as f:
        f.write(blob(rng.choice([0, 10, 700, 1500, 5000])))
for i in range(0, 3000, 3):
    os.remove(os.path.join(crowd, f"{'x' * (i % 40)}file-{i:05}.txt"))

deep = os.path.join(root, *[f"level-{d}" for d in range(12)])
os.makedirs(deep)
open(os.path.join(deep, "bottom.txt"), "w").write("deep\n")

a, b = open(os.path.join(root, "interleaved-a.bin"), "wb"), open(os.path.join(root, "interleaved-b.bin"), "wb")
for _ in range(64):
    a.write(os.urandom(256 * 1024)); a.flush(); os.fsync(a.fileno())
    b.write(os.urandom(256 * 1024)); b.flush(); os.fsync(b.fileno())
a.close(); b.close()

big = os.path.join(root, "grow-shrink.bin")
with open(big, "wb") as f:
    f.write(os.urandom(120 << 20))
os.truncate(big, 300 << 20)
os.truncate(big, 77 << 20)
with open(big, "r+b") as f:
    f.seek(50 << 20); f.write(os.urandom(3 << 20))

names = ["Ünïcödé café – 한글 ✓.txt", "colon: question? star*.txt", "trailing dot.", "spaces  inside .txt", "emoji 🙂 name.txt", "日本語のファイル.txt"]
moved = os.path.join(root, "moved")
os.makedirs(moved)
for name in names:
    path = os.path.join(root, name)
    open(path, "w").write(name)
    os.rename(path, os.path.join(moved, name))
os.rename(moved, os.path.join(root, "renamed-folder"))

tagged = os.path.join(root, "tagged.txt")
open(tagged, "w").write("tags and attributes\n")
subprocess.run(["xattr", "-w", "com.example.note", "hello", tagged], check=True)
subprocess.run(["xattr", "-wx", "com.apple.FinderInfo", "5445585474747874010000000000000000000000000000000000000000000000", tagged], check=True)
subprocess.run(["xattr", "-w", "com.apple.metadata:_kMDItemUserTags", '<?xml version="1.0"?><plist version="1.0"><array><string>Red\n6</string></array></plist>', tagged], check=True)
subprocess.run(["xattr", "-wx", "com.apple.ResourceFork", os.urandom(2000).hex(), tagged], check=True)

for i in range(20):
    open(os.path.join(root, f"empty-{i}.txt"), "w").close()
os.utime(os.path.join(root, "empty-0.txt"), (946684800, 946684800))
print("workload complete")
