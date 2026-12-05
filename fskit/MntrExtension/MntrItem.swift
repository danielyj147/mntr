import FSKit

final class MntrItem: FSItem {
    let id: UInt64

    init(id: UInt64) {
        self.id = id
        super.init()
    }
}

extension FSItem {
    var engineID: UInt64 {
        get throws {
            guard let item = self as? MntrItem else {
                throw posixError(EINVAL)
            }
            return item.id
        }
    }
}
