import os, shutil, struct, sys, time, uuid

def geometry(size):
    sectors = min(size // 512, 65535 * 16 * 255)
    if sectors >= 65535 * 16 * 63:
        per_track, heads = 255, 16
        cylinder_times_heads = sectors // per_track
    else:
        per_track = 17
        cylinder_times_heads = sectors // per_track
        heads = max((cylinder_times_heads + 1023) // 1024, 4)
        if cylinder_times_heads >= heads * 1024 or heads > 16:
            per_track, heads = 31, 16
            cylinder_times_heads = sectors // per_track
        if cylinder_times_heads >= heads * 1024:
            per_track, heads = 63, 16
            cylinder_times_heads = sectors // per_track
    return cylinder_times_heads // heads, heads, per_track

def footer(size):
    cylinders, heads, per_track = geometry(size)
    stamp = int(time.time()) - 946684800
    body = bytearray(512)
    struct.pack_into(">8sIIQI4sI4sQQHBBII16sB", body, 0, b"conectix", 2, 0x00010000, 0xFFFFFFFFFFFFFFFF, stamp, b"mntr", 0x00010000, b"Mac ", size, size, cylinders, heads, per_track, 2, 0, uuid.uuid4().bytes, 0)
    struct.pack_into(">I", body, 64, (~sum(body)) & 0xFFFFFFFF)
    return bytes(body)

raw, vhd = sys.argv[1], sys.argv[2]
size = os.path.getsize(raw)
if size % 512:
    sys.exit(f"{raw}: size {size} is not a multiple of 512")
shutil.copyfile(raw, vhd)
with open(vhd, "ab") as out:
    out.write(footer(size))
print(f"{vhd}: {size} bytes + VHD footer")
