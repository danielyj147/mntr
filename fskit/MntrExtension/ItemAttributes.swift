import FSKit
import Mntr

private let readOnlyFlag: UInt32 = 0x1
private let hiddenFlag: UInt32 = 0x2

extension MntrVolume {
    func identifier(_ id: UInt64) -> FSItem.Identifier {
        id == engine.root ? .rootDirectory : FSItem.Identifier(id)
    }

    func itemType(_ kind: UInt32) -> FSItem.ItemType {
        kind == UInt32(MNTR_DIRECTORY) ? .directory : .file
    }

    func itemAttributes(_ source: mntr_item_attributes) -> FSItem.Attributes {
        let attributes = FSItem.Attributes()
        attributes.type = itemType(source.kind)
        attributes.mode = mode(of: source)
        attributes.uid = getuid()
        attributes.gid = getgid()
        attributes.linkCount = source.links
        attributes.flags = source.flags & hiddenFlag == 0 ? 0 : UInt32(UF_HIDDEN)
        attributes.size = source.size
        attributes.allocSize = source.allocated
        attributes.fileID = identifier(source.id)
        attributes.parentID = source.id == engine.root ? .parentOfRoot : identifier(source.parent)
        attributes.birthTime = timespec(source.created)
        attributes.modifyTime = timespec(source.modified)
        attributes.changeTime = timespec(source.changed)
        attributes.accessTime = timespec(source.accessed)
        return attributes
    }

    private func mode(of source: mntr_item_attributes) -> UInt32 {
        guard itemType(source.kind) == .file else {
            return 0o755
        }
        return source.flags & readOnlyFlag == 0 ? 0o644 : 0o444
    }
}

extension timespec {
    init(_ time: mntr_time) {
        self.init(tv_sec: Int(time.seconds), tv_nsec: Int(time.nanoseconds))
    }
}

extension mntr_time {
    init(_ time: timespec) {
        self.init(seconds: Int64(time.tv_sec), nanoseconds: Int64(time.tv_nsec))
    }
}
