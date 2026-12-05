import Foundation

let target = URL(fileURLWithPath: CommandLine.arguments[1])
let done = DispatchSemaphore(value: 0)
FileManager.default.unmountVolume(at: target, options: []) { error in
    if let error = error as NSError? {
        print("unmount refused: \(error.domain) \(error.code)")
    } else {
        print("unmounted")
    }
    done.signal()
}
done.wait()
