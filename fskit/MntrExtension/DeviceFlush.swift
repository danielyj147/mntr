import Foundation
import Synchronization

final class DeviceFlush: Sendable {
    static let socketPath = "/private/var/run/mntr/control.sock"

    let device: String
    private let connection = Mutex<Int32>(-1)

    init(device: String) {
        self.device = device
    }

    deinit {
        connection.withLock { descriptor in
            if descriptor >= 0 {
                close(descriptor)
            }
        }
    }

    func flush() -> Int32 {
        connection.withLock { descriptor in
            for _ in 0..<2 {
                if descriptor < 0 {
                    descriptor = DeviceFlush.connect()
                }
                guard descriptor >= 0 else {
                    return ENOTCONN
                }
                switch exchange(descriptor, "flush \(device)\n") {
                case .some(true):
                    return 0
                case .some(false):
                    return EIO
                case .none:
                    close(descriptor)
                    descriptor = -1
                }
            }
            return ENOTCONN
        }
    }

    private static func connect() -> Int32 {
        let descriptor = socket(AF_UNIX, SOCK_STREAM, 0)
        guard descriptor >= 0 else {
            return -1
        }
        var enabled: Int32 = 1
        var patience = timeval(tv_sec: 10, tv_usec: 0)
        let configured = setsockopt(descriptor, SOL_SOCKET, SO_NOSIGPIPE, &enabled, socklen_t(MemoryLayout<Int32>.size)) == 0
            && setsockopt(descriptor, SOL_SOCKET, SO_RCVTIMEO, &patience, socklen_t(MemoryLayout<timeval>.size)) == 0
            && setsockopt(descriptor, SOL_SOCKET, SO_SNDTIMEO, &patience, socklen_t(MemoryLayout<timeval>.size)) == 0
        guard configured else {
            close(descriptor)
            return -1
        }
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        withUnsafeMutableBytes(of: &address.sun_path) { raw in
            raw.copyBytes(from: Array(socketPath.utf8).prefix(raw.count - 1))
        }
        let connected = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(descriptor, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) }
        }
        guard connected == 0 else {
            close(descriptor)
            return -1
        }
        return descriptor
    }

    private func exchange(_ descriptor: Int32, _ request: String) -> Bool? {
        let bytes = Array(request.utf8)
        guard bytes.withUnsafeBytes({ write(descriptor, $0.baseAddress, $0.count) }) == bytes.count else {
            return nil
        }
        var reply: [UInt8] = []
        var chunk = [UInt8](repeating: 0, count: 256)
        while reply.filter({ $0 == UInt8(ascii: "\n") }).count < 2 {
            let got = read(descriptor, &chunk, chunk.count)
            guard got > 0 else {
                return nil
            }
            reply.append(contentsOf: chunk.prefix(got))
        }
        return reply.starts(with: Array("ok\n".utf8))
    }
}
