import FSKit
import Mntr

extension MntrVolume: FSVolume.XattrOperations {
    func getXattr(named name: FSFileName, of item: FSItem, replyHandler reply: @escaping @Sendable (Data?, (any Error)?) -> Void) {
        respond(reply) {
            try engine.xattr(try name.engineName, of: try item.engineID)
        }
    }

    func setXattr(named name: FSFileName, to value: Data?, on item: FSItem, policy: FSVolume.SetXattrPolicy, replyHandler reply: @escaping @Sendable ((any Error)?) -> Void) {
        respond(reply) {
            let id = try item.engineID
            let key = try name.engineName
            let value = value ?? Data()
            switch policy {
            case .alwaysSet: try engine.setXattr(key, of: id, to: value, policy: UInt32(MNTR_XATTR_EITHER))
            case .mustCreate: try engine.setXattr(key, of: id, to: value, policy: UInt32(MNTR_XATTR_CREATE))
            case .mustReplace: try engine.setXattr(key, of: id, to: value, policy: UInt32(MNTR_XATTR_REPLACE))
            case .delete: try engine.removeXattr(key, of: id)
            @unknown default: throw posixError(EINVAL)
            }
        }
    }

    func listXattrs(of item: FSItem, replyHandler reply: @escaping @Sendable ([FSFileName]?, (any Error)?) -> Void) {
        respond(reply) {
            try engine.xattrNames(of: try item.engineID).map { FSFileName(string: $0) }
        }
    }
}
