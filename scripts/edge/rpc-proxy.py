import os, socket, struct, sys, threading

listen_port, server_port, poison = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3]
NFS, READ = 100003, 6
LAST = 0x80000000


def records(stream):
    buffer = b""
    while True:
        header = stream.recv(4, socket.MSG_WAITALL)
        if len(header) < 4:
            return
        (mark,) = struct.unpack(">I", header)
        length = mark & ~LAST
        body = b""
        while len(body) < length:
            chunk = stream.recv(length - len(body))
            if not chunk:
                return
            body += chunk
        buffer += body
        if mark & LAST:
            yield buffer
            buffer = b""


def send(stream, record):
    stream.sendall(struct.pack(">I", LAST | len(record)) + record)


def calls(client, server, reads):
    for record in records(client):
        xid, kind, rpc_version, program, version, procedure = struct.unpack(">6I", record[:24])
        if program == NFS and procedure == READ:
            reads.add(xid)
        send(server, record)
    server.close()


def replies(server, client, reads):
    for record in records(server):
        (xid,) = struct.unpack(">I", record[:4])
        mode = open(poison).read().strip() if os.path.exists(poison) else ""
        if xid in reads and mode == "drop":
            continue
        if xid in reads and mode == "system-error":
            record = struct.pack(">6I", xid, 1, 0, 0, 0, 5)
        send(client, record)
    client.close()


listener = socket.socket()
listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
listener.bind(("127.0.0.1", listen_port))
listener.listen()
print("proxying", flush=True)
while True:
    client, _ = listener.accept()
    server = socket.create_connection(("127.0.0.1", server_port))
    reads = set()
    threading.Thread(target=calls, args=(client, server, reads), daemon=True).start()
    threading.Thread(target=replies, args=(server, client, reads), daemon=True).start()
