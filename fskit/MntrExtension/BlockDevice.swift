import FSKit
import Mntr

final class BlockDevice {
    let resource: FSBlockDeviceResource
    let drive: DeviceFlush?

    init(_ resource: FSBlockDeviceResource, drive: DeviceFlush? = nil) {
        self.resource = resource
        self.drive = drive
    }

    var blockSize: UInt64 {
        resource.blockSize
    }

    var size: UInt64 {
        resource.blockSize * resource.blockCount
    }

    var isWritable: Bool {
        resource.isWritable
    }

    func read(at offset: UInt64, into buffer: UnsafeMutableRawBufferPointer) -> Int32 {
        transfer(buffer.count) { done in
            try resource.read(into: UnsafeMutableRawBufferPointer(rebasing: buffer[done...]), startingAt: off_t(offset) + off_t(done), length: buffer.count - done)
        }
    }

    func write(at offset: UInt64, from buffer: UnsafeRawBufferPointer) -> Int32 {
        transfer(buffer.count) { done in
            try resource.write(from: UnsafeRawBufferPointer(rebasing: buffer[done...]), startingAt: off_t(offset) + off_t(done), length: buffer.count - done)
        }
    }

    func flush() -> Int32 {
        do {
            try resource.metadataFlush()
        } catch {
            return errnoCode(of: error)
        }
        return drive?.flush() ?? 0
    }

    func descriptor(context: UnsafeMutableRawPointer) -> mntr_device {
        mntr_device(context: context, block_size: blockSize, size: size, read: readBlocks, write: writeBlocks, flush: flushBlocks)
    }

    private func transfer(_ length: Int, _ step: (Int) throws -> Int) -> Int32 {
        var done = 0
        while done < length {
            do {
                let moved = try step(done)
                guard moved > 0 else {
                    return EIO
                }
                done += moved
            } catch {
                return errnoCode(of: error)
            }
        }
        return 0
    }
}

private func device(_ context: UnsafeMutableRawPointer?) -> BlockDevice {
    Unmanaged<BlockDevice>.fromOpaque(context!).takeUnretainedValue()
}

private let readBlocks: @convention(c) (UnsafeMutableRawPointer?, UInt64, UnsafeMutablePointer<UInt8>?, UInt64) -> Int32 = { context, offset, buffer, length in
    device(context).read(at: offset, into: UnsafeMutableRawBufferPointer(start: buffer, count: Int(length)))
}

private let writeBlocks: @convention(c) (UnsafeMutableRawPointer?, UInt64, UnsafePointer<UInt8>?, UInt64) -> Int32 = { context, offset, buffer, length in
    device(context).write(at: offset, from: UnsafeRawBufferPointer(start: buffer, count: Int(length)))
}

private let flushBlocks: @convention(c) (UnsafeMutableRawPointer?) -> Int32 = { context in
    device(context).flush()
}
