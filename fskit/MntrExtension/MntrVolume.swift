import FSKit

final class MntrVolume: FSVolume, FSVolume.Operations {
    let engine: Engine
    let device: BlockDevice
    let items = ItemTable()

    init(engine: Engine, device: BlockDevice, identifier: UUID) {
        self.engine = engine
        self.device = device
        super.init(volumeID: FSVolume.Identifier(uuid: identifier), volumeName: FSFileName(string: ""))
    }

    func activate(options: FSTaskOptions, replyHandler reply: @escaping @Sendable (FSItem?, (any Error)?) -> Void) {
        reply(items.item(engine.root), nil)
    }

    func deactivate(options: FSDeactivateOptions, replyHandler reply: @escaping @Sendable ((any Error)?) -> Void) {
        reply(nil)
    }

    func mount(options: FSTaskOptions, replyHandler reply: @escaping @Sendable ((any Error)?) -> Void) {
        reply(engine.isOpen ? nil : posixError(EIO))
    }

    func unmount(replyHandler reply: @escaping @Sendable () -> Void) {
        do {
            try engine.close()
        } catch {
            log.error("unmount failed: errno \(errnoCode(of: error))")
        }
        reply()
    }

    func synchronize(flags: FSSyncFlags, replyHandler reply: @escaping @Sendable ((any Error)?) -> Void) {
        respond(reply) { try engine.sync() }
    }

    func reclaimItem(_ item: FSItem, replyHandler reply: @escaping @Sendable ((any Error)?) -> Void) {
        reply(nil)
    }
}
