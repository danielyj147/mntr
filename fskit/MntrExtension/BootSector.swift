import Foundation

struct BootSector {
    private static let oemID = Array("NTFS    ".utf8)
    private static let containerPrefix = Array("mntrNTFS".utf8)

    let serialNumber: UInt64

    init?(_ bytes: UnsafeRawBufferPointer) {
        guard bytes.count >= 512, Array(bytes[3..<11]) == Self.oemID else {
            return nil
        }
        serialNumber = UInt64(littleEndian: bytes.loadUnaligned(fromByteOffset: 0x48, as: UInt64.self))
    }

    static func read(from device: BlockDevice) throws -> BootSector? {
        var bytes = [UInt8](repeating: 0, count: Int(max(device.blockSize, 512)))
        try check(bytes.withUnsafeMutableBytes { device.read(at: 0, into: $0) })
        return bytes.withUnsafeBytes { BootSector($0) }
    }

    var uuid: UUID {
        let bytes = Self.containerPrefix + withUnsafeBytes(of: serialNumber.littleEndian, Array.init)
        return bytes.withUnsafeBufferPointer { NSUUID(uuidBytes: $0.baseAddress) as UUID }
    }
}
