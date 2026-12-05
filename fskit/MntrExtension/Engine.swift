import Foundation
import Mntr
import Synchronization

final class Engine {
    struct Entry {
        let name: String
        let id: UInt64
        let kind: UInt32
        let cookie: UInt64
        let verifier: UInt64
    }

    let root: UInt64
    let isWritable: Bool
    private let handle: Atomic<OpaquePointer?>
    private let device: Unmanaged<BlockDevice>

    private init(handle: OpaquePointer, device: Unmanaged<BlockDevice>, root: UInt64, isWritable: Bool) {
        self.handle = Atomic(handle)
        self.device = device
        self.root = root
        self.isWritable = isWritable
    }

    deinit {
        try? close()
    }

    static func mount(_ device: BlockDevice, writable: Bool) throws -> (engine: Engine, report: mntr_mount_report) {
        let context = Unmanaged.passRetained(device)
        var report = mntr_mount_report()
        var error: Int32 = 0
        guard let handle = mntr_mount(device.descriptor(context: context.toOpaque()), writable, &report, &error) else {
            context.release()
            throw posixError(error == 0 ? EIO : error)
        }
        var root: UInt64 = 0
        let status = mntr_root(handle, &root)
        guard status == 0 else {
            _ = mntr_unmount(handle)
            context.release()
            throw posixError(status)
        }
        return (Engine(handle: handle, device: context, root: root, isWritable: report.writable), report)
    }

    var isOpen: Bool {
        handle.load(ordering: .acquiring) != nil
    }

    func close() throws {
        guard let fs = handle.exchange(nil, ordering: .acquiringAndReleasing) else {
            return
        }
        defer { device.release() }
        try check(mntr_unmount(fs))
    }

    func sync() throws {
        try call { mntr_sync($0) }
    }

    func attributes(of id: UInt64) throws -> mntr_item_attributes {
        var attributes = mntr_item_attributes()
        try call { mntr_attributes($0, id, &attributes) }
        return attributes
    }

    func lookup(_ name: String, in directory: UInt64) throws -> mntr_item_attributes {
        var attributes = mntr_item_attributes()
        try call { mntr_lookup($0, directory, name, &attributes) }
        return attributes
    }

    func create(_ name: String, in directory: UInt64, kind: UInt32) throws -> mntr_item_attributes {
        var attributes = mntr_item_attributes()
        try call { mntr_create($0, directory, name, kind, &attributes) }
        return attributes
    }

    func remove(_ name: String, from directory: UInt64) throws {
        try call { mntr_remove($0, directory, name) }
    }

    func rename(_ name: String, in source: UInt64, to newName: String, in destination: UInt64, replacing: Bool) throws {
        try call { mntr_rename($0, source, name, destination, newName, replacing) }
    }

    func truncate(_ id: UInt64, to size: UInt64) throws {
        try call { mntr_truncate($0, id, size) }
    }

    func setTimes(_ times: mntr_new_times, of id: UInt64) throws {
        var times = times
        var attributes = mntr_item_attributes()
        try call { mntr_set_times($0, id, &times, &attributes) }
    }

    func read(_ id: UInt64, at offset: UInt64, into buffer: UnsafeMutableRawBufferPointer) throws -> Int {
        guard let base = buffer.baseAddress, buffer.count > 0 else {
            return 0
        }
        var done: UInt64 = 0
        try call { mntr_read($0, id, offset, base.assumingMemoryBound(to: UInt8.self), UInt64(buffer.count), &done) }
        return Int(done)
    }

    func write(_ id: UInt64, at offset: UInt64, from buffer: UnsafeRawBufferPointer) throws {
        guard let base = buffer.baseAddress, buffer.count > 0 else {
            return
        }
        try call { mntr_write($0, id, offset, base.assumingMemoryBound(to: UInt8.self), UInt64(buffer.count)) }
    }

    func readDirectory(_ directory: UInt64, from cookie: UInt64, into deliver: (Entry) -> Bool) throws -> UInt64 {
        let verifier = UnsafeMutablePointer<UInt64>.allocate(capacity: 1)
        verifier.initialize(to: 0)
        defer { verifier.deallocate() }
        try withoutActuallyEscaping(deliver) { deliver in
            let sink = DirectorySink(deliver: deliver, verifier: verifier)
            try withExtendedLifetime(sink) {
                try call { mntr_read_directory($0, directory, cookie, directorySink, Unmanaged.passUnretained(sink).toOpaque(), verifier) }
            }
        }
        return verifier.pointee
    }

    func xattr(_ name: String, of id: UInt64) throws -> Data {
        while true {
            var length: UInt64 = 0
            try call { mntr_xattr_get($0, id, name, nil, 0, &length) }
            guard length > 0 else {
                return Data()
            }
            var value = Data(count: Int(length))
            var stored: UInt64 = 0
            let code = value.withUnsafeMutableBytes { buffer in
                status { mntr_xattr_get($0, id, name, buffer.baseAddress?.assumingMemoryBound(to: UInt8.self), length, &stored) }
            }
            if code == ERANGE {
                continue
            }
            try check(code)
            return value.prefix(Int(stored))
        }
    }

    func setXattr(_ name: String, of id: UInt64, to value: Data, policy: UInt32) throws {
        try value.withUnsafeBytes { buffer in
            try call { mntr_xattr_set($0, id, name, buffer.baseAddress?.assumingMemoryBound(to: UInt8.self), UInt64(buffer.count), policy) }
        }
    }

    func removeXattr(_ name: String, of id: UInt64) throws {
        try call { mntr_xattr_remove($0, id, name) }
    }

    func xattrNames(of id: UInt64) throws -> [String] {
        let collector = NameCollector()
        try withExtendedLifetime(collector) {
            try call { mntr_xattr_names($0, id, nameSink, Unmanaged.passUnretained(collector).toOpaque()) }
        }
        return collector.names
    }

    func verify() throws -> mntr_check_summary {
        var summary = mntr_check_summary()
        try call { mntr_check($0, &summary) }
        return summary
    }

    func space() throws -> mntr_space_info {
        var space = mntr_space_info()
        try call { mntr_space($0, &space) }
        return space
    }

    private func status(_ body: (OpaquePointer) -> Int32) -> Int32 {
        guard let fs = handle.load(ordering: .acquiring) else {
            return EIO
        }
        return body(fs)
    }

    private func call(_ body: (OpaquePointer) -> Int32) throws {
        try check(status(body))
    }
}

extension mntr_mount_report {
    var reasonText: String {
        withUnsafeBytes(of: reason) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
    }
}

private final class DirectorySink {
    let deliver: (Engine.Entry) -> Bool
    let verifier: UnsafeMutablePointer<UInt64>

    init(deliver: @escaping (Engine.Entry) -> Bool, verifier: UnsafeMutablePointer<UInt64>) {
        self.deliver = deliver
        self.verifier = verifier
    }
}

private let directorySink: mntr_entry_sink = { context, name, id, kind, cookie in
    let sink = Unmanaged<DirectorySink>.fromOpaque(context!).takeUnretainedValue()
    return sink.deliver(Engine.Entry(name: String(cString: name!), id: id, kind: kind, cookie: cookie, verifier: sink.verifier.pointee))
}

private final class NameCollector {
    var names: [String] = []
}

private let nameSink: mntr_name_sink = { context, name in
    Unmanaged<NameCollector>.fromOpaque(context!).takeUnretainedValue().names.append(String(cString: name!))
}
