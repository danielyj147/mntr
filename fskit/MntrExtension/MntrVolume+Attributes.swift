import FSKit
import Mntr

extension MntrVolume {
    func getAttributes(_ desiredAttributes: FSItem.GetAttributesRequest, of item: FSItem, replyHandler reply: @escaping @Sendable (FSItem.Attributes?, (any Error)?) -> Void) {
        respond(reply) {
            itemAttributes(try engine.attributes(of: try item.engineID))
        }
    }

    func setAttributes(_ newAttributes: FSItem.SetAttributesRequest, on item: FSItem, replyHandler reply: @escaping @Sendable (FSItem.Attributes?, (any Error)?) -> Void) {
        respond(reply) {
            let id = try item.engineID
            try apply(newAttributes, to: try engine.attributes(of: id))
            return itemAttributes(try engine.attributes(of: id))
        }
    }

    func apply(_ request: FSItem.SetAttributesRequest, to item: mntr_item_attributes) throws {
        if request.isValid(.size) && itemType(item.kind) == .file {
            try engine.truncate(item.id, to: request.size)
            request.consumedAttributes.insert(.size)
        }
        let (times, applied) = newTimes(from: request)
        if !applied.isEmpty {
            try engine.setTimes(times, of: item.id)
            request.consumedAttributes.formUnion(applied)
        }
    }

    private func newTimes(from request: FSItem.SetAttributesRequest) -> (mntr_new_times, FSItem.Attribute) {
        var times = mntr_new_times()
        var applied: FSItem.Attribute = []
        if request.isValid(.birthTime) {
            times.set_created = true
            times.created = mntr_time(request.birthTime)
            applied.insert(.birthTime)
        }
        if request.isValid(.modifyTime) {
            times.set_modified = true
            times.modified = mntr_time(request.modifyTime)
            applied.insert(.modifyTime)
        }
        if request.isValid(.changeTime) {
            times.set_changed = true
            times.changed = mntr_time(request.changeTime)
            applied.insert(.changeTime)
        }
        if request.isValid(.accessTime) {
            times.set_accessed = true
            times.accessed = mntr_time(request.accessTime)
            applied.insert(.accessTime)
        }
        return (times, applied)
    }
}
