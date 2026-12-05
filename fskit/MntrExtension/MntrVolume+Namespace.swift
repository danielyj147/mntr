import FSKit
import Mntr

extension MntrVolume {
    func lookupItem(named name: FSFileName, inDirectory directory: FSItem, replyHandler reply: @escaping @Sendable (FSItem?, FSFileName?, (any Error)?) -> Void) {
        respond(reply) {
            let directoryID = try directory.engineID
            switch name.string {
            case ".":
                return (directory, name)
            case "..":
                return (items.item(try parent(of: directoryID)), name)
            default:
                return (items.item(try engine.lookup(try name.engineName, in: directoryID).id), name)
            }
        }
    }

    func createItem(named name: FSFileName, type: FSItem.ItemType, inDirectory directory: FSItem, attributes newAttributes: FSItem.SetAttributesRequest, replyHandler reply: @escaping @Sendable (FSItem?, FSFileName?, (any Error)?) -> Void) {
        respond(reply) {
            let created = try engine.create(try name.engineName, in: try directory.engineID, kind: try kind(of: type))
            try apply(newAttributes, to: created)
            return (items.item(created.id), name)
        }
    }

    func removeItem(_ item: FSItem, named name: FSFileName, fromDirectory directory: FSItem, replyHandler reply: @escaping @Sendable ((any Error)?) -> Void) {
        respond(reply) {
            try engine.remove(try name.engineName, from: try directory.engineID)
        }
    }

    func renameItem(_ item: FSItem, inDirectory sourceDirectory: FSItem, named sourceName: FSFileName, to destinationName: FSFileName, inDirectory destinationDirectory: FSItem, overItem: FSItem?, replyHandler reply: @escaping @Sendable (FSFileName?, (any Error)?) -> Void) {
        respond(reply) {
            try engine.rename(try sourceName.engineName, in: try sourceDirectory.engineID, to: try destinationName.engineName, in: try destinationDirectory.engineID, replacing: overItem != nil)
            return destinationName
        }
    }

    func createSymbolicLink(named name: FSFileName, inDirectory directory: FSItem, attributes newAttributes: FSItem.SetAttributesRequest, linkContents contents: FSFileName, replyHandler reply: @escaping @Sendable (FSItem?, FSFileName?, (any Error)?) -> Void) {
        reply(nil, nil, posixError(ENOTSUP))
    }

    func createLink(to item: FSItem, named name: FSFileName, inDirectory directory: FSItem, replyHandler reply: @escaping @Sendable (FSFileName?, (any Error)?) -> Void) {
        reply(nil, posixError(ENOTSUP))
    }

    func readSymbolicLink(_ item: FSItem, replyHandler reply: @escaping @Sendable (FSFileName?, (any Error)?) -> Void) {
        reply(nil, posixError(ENOTSUP))
    }

    func parent(of id: UInt64) throws -> UInt64 {
        id == engine.root ? id : try engine.attributes(of: id).parent
    }

    private func kind(of type: FSItem.ItemType) throws -> UInt32 {
        switch type {
        case .file: UInt32(MNTR_FILE)
        case .directory: UInt32(MNTR_DIRECTORY)
        default: throw posixError(ENOTSUP)
        }
    }
}
