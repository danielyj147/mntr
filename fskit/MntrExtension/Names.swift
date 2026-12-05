import FSKit

extension FSFileName {
    var engineName: String {
        get throws {
            guard let string else {
                throw posixError(EINVAL)
            }
            return string.precomposedStringWithCanonicalMapping
        }
    }
}
