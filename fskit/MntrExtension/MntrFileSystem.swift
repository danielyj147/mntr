import FSKit
import Synchronization

final class MntrFileSystem: FSUnaryFileSystem, FSUnaryFileSystemOperations {
    struct Held {
        var resource: FSBlockDeviceResource?
        var engine: Engine?
    }

    let held = Mutex(Held())

    func probeResource(resource: FSResource, replyHandler reply: @escaping @Sendable (FSProbeResult?, (any Error)?) -> Void) {
        respond(reply) {
            guard let resource = resource as? FSBlockDeviceResource,
                  let boot = try BootSector.read(from: BlockDevice(resource))
            else {
                return .notRecognized
            }
            held.withLock { $0.resource = resource }
            return .usable(name: "", containerID: FSContainerIdentifier(uuid: boot.uuid))
        }
    }

    func loadResource(resource: FSResource, options: FSTaskOptions, replyHandler reply: @escaping @Sendable (FSVolume?, (any Error)?) -> Void) {
        respond(reply) {
            guard let resource = resource as? FSBlockDeviceResource else {
                throw FSError(.resourceUnrecognized)
            }
            let requested = resource.isWritable && !options.taskOptions.contains("--rdonly")
            let drive = requested ? DeviceFlush(device: resource.bsdName) : nil
            let flushable = drive.map { $0.flush() == 0 } ?? false
            if requested && !flushable {
                log.error("mounting read-only: mntr-daemon could not flush \(resource.bsdName, privacy: .public), so writes could not be made crash-safe")
            }
            let device = BlockDevice(resource, drive: flushable ? drive : nil)
            guard let boot = try BootSector.read(from: device) else {
                throw FSError(.resourceUnrecognized)
            }
            let (engine, report) = try Engine.mount(device, writable: requested && flushable)
            log.notice("mounted writable=\(report.writable) repaired=\(report.repaired) left_for_chkdsk=\(report.left_for_chkdsk) reason=\(report.reasonText, privacy: .private)")
            held.withLock { $0 = Held(resource: resource, engine: engine) }
            containerStatus = .ready
            return MntrVolume(engine: engine, device: device, identifier: boot.uuid)
        }
    }

    func unloadResource(resource: FSResource, options: FSTaskOptions, replyHandler reply: @escaping @Sendable ((any Error)?) -> Void) {
        held.withLock { $0 = Held() }
        reply(nil)
    }
}
