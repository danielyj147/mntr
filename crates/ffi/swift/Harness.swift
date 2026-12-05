import Foundation
import Mntr

final class ImageFile {
    let descriptor: Int32
    let size: UInt64

    init(path: String) {
        descriptor = open(path, O_RDWR)
        precondition(descriptor >= 0, "cannot open \(path)")
        var info = stat()
        fstat(descriptor, &info)
        size = UInt64(info.st_size)
    }
}

func file(_ context: UnsafeMutableRawPointer?) -> ImageFile {
    Unmanaged<ImageFile>.fromOpaque(context!).takeUnretainedValue()
}

let readBlocks: @convention(c) (UnsafeMutableRawPointer?, UInt64, UnsafeMutablePointer<UInt8>?, UInt64) -> Int32 = { context, offset, buffer, length in
    pread(file(context).descriptor, buffer, Int(length), off_t(offset)) == Int(length) ? 0 : EIO
}
let writeBlocks: @convention(c) (UnsafeMutableRawPointer?, UInt64, UnsafePointer<UInt8>?, UInt64) -> Int32 = { context, offset, buffer, length in
    pwrite(file(context).descriptor, buffer, Int(length), off_t(offset)) == Int(length) ? 0 : EIO
}
let flushBlocks: @convention(c) (UnsafeMutableRawPointer?) -> Int32 = { context in
    fcntl(file(context).descriptor, F_FULLFSYNC) == 0 ? 0 : EIO
}

var failures: [String] = []
func expect(_ what: String, _ holds: Bool) {
    if !holds { failures.append(what) }
}
func check(_ what: String, _ code: Int32) {
    if code != 0 { failures.append("\(what): errno \(code)") }
}

let image = ImageFile(path: CommandLine.arguments[1])
let device = mntr_device(context: Unmanaged.passUnretained(image).toOpaque(), block_size: 512, size: image.size, read: readBlocks, write: writeBlocks, flush: flushBlocks)
var report = mntr_mount_report()
var error: Int32 = 0
guard let fs = mntr_mount(device, true, &report, &error) else {
    print("mount failed: errno \(error)")
    exit(1)
}
print("mounted writable=\(report.writable)")

var root: UInt64 = 0
check("root", mntr_root(fs, &root))
var directory = mntr_item_attributes()
check("create directory", mntr_create(fs, root, "swift-bridge", UInt32(MNTR_DIRECTORY), &directory))
var hello = mntr_item_attributes()
check("create file", mntr_create(fs, directory.id, "hello.txt", UInt32(MNTR_FILE), &hello))
let greeting = Array("hello from swift through the C ABI".utf8)
check("write", mntr_write(fs, hello.id, 0, greeting, UInt64(greeting.count)))
var back = [UInt8](repeating: 0, count: 64)
var done: UInt64 = 0
check("read", mntr_read(fs, hello.id, 0, &back, UInt64(back.count), &done))
expect("read back", Array(back[0..<Int(done)]) == greeting)

let finderInfo = (0..<32).map { UInt8($0 * 3) }
check("set FinderInfo", mntr_xattr_set(fs, hello.id, "com.apple.FinderInfo", finderInfo, 32, UInt32(MNTR_XATTR_CREATE)))
var length: UInt64 = 0
check("FinderInfo size", mntr_xattr_get(fs, hello.id, "com.apple.FinderInfo", nil, 0, &length))
var small = [UInt8](repeating: 0, count: 4)
expect("small buffer gives ERANGE", mntr_xattr_get(fs, hello.id, "com.apple.FinderInfo", &small, 4, &length) == ERANGE)
var value = [UInt8](repeating: 0, count: Int(length))
check("FinderInfo value", mntr_xattr_get(fs, hello.id, "com.apple.FinderInfo", &value, length, &length))
expect("FinderInfo round trip", value == finderInfo)

final class Names { var all: [String] = [] }
let names = Names()
let collect: @convention(c) (UnsafeMutableRawPointer?, UnsafePointer<CChar>?, UInt64, UInt32, UInt64) -> Bool = { context, name, _, _, _ in
    Unmanaged<Names>.fromOpaque(context!).takeUnretainedValue().all.append(String(cString: name!))
    return true
}
var verifier: UInt64 = 0
check("list root", mntr_read_directory(fs, root, 0, collect, Unmanaged.passUnretained(names).toOpaque(), &verifier))
expect("root lists the new directory", names.all.contains("swift-bridge"))
expect("root hides metafiles", !names.all.contains("$MFT"))

var missing = mntr_item_attributes()
expect("lookup of missing name is ENOENT", mntr_lookup(fs, directory.id, "nope", &missing) == ENOENT)
check("rename", mntr_rename(fs, directory.id, "hello.txt", directory.id, "renamed.txt", false))
var renamed = mntr_item_attributes()
check("lookup renamed", mntr_lookup(fs, directory.id, "renamed.txt", &renamed))
expect("same item after rename", renamed.id == hello.id)

var times = mntr_new_times()
times.set_modified = true
times.modified = mntr_time(seconds: 1_700_000_000, nanoseconds: 123_456_700)
var touched = mntr_item_attributes()
check("set times", mntr_set_times(fs, hello.id, &times, &touched))
expect("modified time round trip", touched.modified.seconds == 1_700_000_000 && touched.modified.nanoseconds == 123_456_700)

expect("zero-length write with null buffer", mntr_write(fs, hello.id, 0, nil, 0) == 0)
var nothing: UInt64 = 99
expect("zero-length read with null buffer", mntr_read(fs, hello.id, 0, nil, 0, &nothing) == 0 && nothing == 0)

var space = mntr_space_info()
check("space", mntr_space(fs, &space))
expect("space is sane", space.total_clusters > space.free_clusters && space.cluster_size >= 512)
var summary = mntr_check_summary()
check("check", mntr_check(fs, &summary))
print("check summary errors=\(summary.errors) leaks=\(summary.leaks) notes=\(summary.notes)")
expect("check finds no errors after the run", summary.errors == 0)
check("unmount", mntr_unmount(fs))

print("failures \(failures.count)")
failures.forEach { print("  \($0)") }
exit(failures.isEmpty ? 0 : 1)
