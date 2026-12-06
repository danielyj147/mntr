import fcntl, os, sys, time
d = sys.argv[1]
mark = lambda s: (open(os.path.join(d, "mark-" + s), "w").close(), time.sleep(0.3))
mark("close")
with open(os.path.join(d, "a"), "wb") as f:
    f.write(b"x" * 4096)
time.sleep(0.3)
mark("fsync")
f = open(os.path.join(d, "b"), "wb"); f.write(b"x" * 4096); f.flush(); os.fsync(f.fileno()); time.sleep(0.3); mark("fsync-close"); f.close(); time.sleep(0.3)
mark("fullfsync")
f = open(os.path.join(d, "c"), "wb"); f.write(b"x" * 4096); f.flush(); fcntl.fcntl(f.fileno(), fcntl.F_FULLFSYNC); time.sleep(0.3); mark("fullfsync-close"); f.close(); time.sleep(0.3)
mark("big-close")
with open(os.path.join(d, "e"), "wb") as f:
    f.write(os.urandom(3 << 20))
time.sleep(0.3)
mark("end")
