import socket, struct, sys

port, serial = int(sys.argv[1]), int(sys.argv[2], 16)

def rpc(program, version, procedure, body):
    xid = 0x1234
    call = struct.pack(">IIIIII", xid, 0, 2, program, version, procedure)
    cred = struct.pack(">II", 0, 0) + b"localhost\0\0\0" + struct.pack(">III", 0, 0, 0)
    call += struct.pack(">I", 1) + struct.pack(">I", len(cred)) + cred + struct.pack(">II", 0, 0) + body
    s = socket.create_connection(("127.0.0.1", port))
    s.sendall(struct.pack(">I", 0x80000000 | len(call)) + call)
    header = s.recv(4)
    length = struct.unpack(">I", header)[0] & 0x7fffffff
    reply = b""
    while len(reply) < length:
        reply += s.recv(length - len(reply))
    return reply[24:]

def opaque(data):
    return struct.pack(">I", len(data)) + data + b"\0" * (-len(data) % 4)

mnt = rpc(100005, 3, 1, opaque(b"/"))
print("MNT of / :", "refused" if struct.unpack(">I", mnt[:4])[0] == 13 else "ADMITTED")
root_reference = (5 << 48) | 5
forged = b"MNTR" + struct.pack(">Q", serial) + struct.pack(">Q", root_reference) + struct.pack(">Q", 0)
status = struct.unpack(">I", rpc(100003, 3, 1, opaque(forged))[:4])[0]
print("GETATTR with a guessed secret:", "refused (stale)" if status == 70 else f"status {status}")
