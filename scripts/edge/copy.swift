import Foundation

do {
    try FileManager.default.copyItem(atPath: CommandLine.arguments[1], toPath: CommandLine.arguments[2])
} catch {
    print("copy failed: \(error)")
    exit(1)
}
