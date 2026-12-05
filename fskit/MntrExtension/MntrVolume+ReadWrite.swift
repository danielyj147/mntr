import FSKit

extension MntrVolume: FSVolume.ReadWriteOperations {
    func read(from item: FSItem, at offset: off_t, length: Int, into buffer: FSMutableFileDataBuffer, replyHandler reply: @escaping @Sendable (Int, (any Error)?) -> Void) {
        respond(reply, failing: 0) {
            let id = try item.engineID
            let start = try position(offset)
            return try buffer.withUnsafeMutableBytes { bytes in
                try engine.read(id, at: start, into: UnsafeMutableRawBufferPointer(rebasing: bytes.prefix(length)))
            }
        }
    }

    func write(contents: Data, to item: FSItem, at offset: off_t, replyHandler reply: @escaping @Sendable (Int, (any Error)?) -> Void) {
        respond(reply, failing: 0) {
            let id = try item.engineID
            let start = try position(offset)
            try contents.withUnsafeBytes { try engine.write(id, at: start, from: $0) }
            return contents.count
        }
    }

    private func position(_ offset: off_t) throws -> UInt64 {
        guard offset >= 0 else {
            throw posixError(EINVAL)
        }
        return UInt64(offset)
    }
}
