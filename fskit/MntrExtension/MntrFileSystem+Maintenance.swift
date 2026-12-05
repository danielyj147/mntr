import FSKit
import Mntr

extension MntrFileSystem: FSManageableResourceMaintenanceOperations {
    func startCheck(task: FSTask, options: FSTaskOptions) throws -> Progress {
        let (resource, mounted) = held.withLock { ($0.resource, $0.engine) }
        guard mounted != nil || resource != nil else {
            throw FSError(.resourceUnrecognized)
        }
        let progress = Progress(totalUnitCount: 1)
        DispatchQueue.global(qos: .userInitiated).async {
            do {
                let summary = try Self.check(mounted: mounted, resource: resource)
                let verdict = summary.errors == 0 ? "clean" : "needs chkdsk"
                task.logMessage("mntr check: \(summary.errors) errors, \(summary.leaks) leaks, \(summary.notes) notes: \(verdict)")
                log.notice("check errors=\(summary.errors) leaks=\(summary.leaks) notes=\(summary.notes) mounted=\(mounted != nil)")
                progress.completedUnitCount = 1
                task.didComplete(error: nil)
            } catch {
                log.error("check failed: errno \(errnoCode(of: error))")
                task.didComplete(error: error)
            }
        }
        return progress
    }

    func startFormat(task: FSTask, options: FSTaskOptions) throws -> Progress {
        throw posixError(ENOTSUP)
    }

    private static func check(mounted: Engine?, resource: FSBlockDeviceResource?) throws -> mntr_check_summary {
        if let mounted {
            return try mounted.verify()
        }
        guard let resource else {
            throw posixError(ENXIO)
        }
        let (engine, _) = try Engine.mount(BlockDevice(resource), writable: false)
        defer { try? engine.close() }
        return try engine.verify()
    }
}
