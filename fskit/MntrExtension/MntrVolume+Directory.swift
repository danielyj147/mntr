import FSKit
import Mntr

private let dotCount: UInt64 = 2

private struct Row {
    let name: String
    let id: UInt64
    let kind: UInt32
    let nextCookie: UInt64
}

private func directoryVerifier(_ engineVerifier: UInt64) -> FSDirectoryVerifier {
    let verifier = FSDirectoryVerifier(rawValue: engineVerifier)
    return verifier == .initial ? FSDirectoryVerifier(rawValue: engineVerifier &+ 1) : verifier
}

extension MntrVolume {
    func enumerateDirectory(_ directory: FSItem, startingAt cookie: FSDirectoryCookie, verifier: FSDirectoryVerifier, attributes: FSItem.GetAttributesRequest?, packer: FSDirectoryEntryPacker, replyHandler reply: @escaping @Sendable (FSDirectoryVerifier, (any Error)?) -> Void) {
        respond(reply, failing: verifier) {
            let directoryID = try directory.engineID
            let start = cookie == .initial ? 0 : cookie.rawValue
            var dots = attributes == nil ? try dotRows(of: directoryID).filter { $0.nextCookie > start } : []
            var full = false
            var stale = false
            var failure: (any Error)?

            func isStale(_ current: UInt64) -> Bool {
                cookie != .initial && verifier != .initial && verifier != directoryVerifier(current)
            }

            func pack(_ row: Row) throws -> Bool {
                let rowAttributes = try attributes.map { _ in itemAttributes(try engine.attributes(of: row.id)) }
                full = !packer.packEntry(name: FSFileName(string: row.name), itemType: itemType(row.kind), itemID: identifier(row.id), nextCookie: FSDirectoryCookie(rawValue: row.nextCookie), attributes: rowAttributes)
                return !full
            }

            func packDots() throws -> Bool {
                while let dot = dots.first {
                    guard try pack(dot) else {
                        return false
                    }
                    dots.removeFirst()
                }
                return true
            }

            let current = try engine.readDirectory(directoryID, from: max(start, dotCount) - dotCount) { entry in
                guard !isStale(entry.verifier) else {
                    stale = true
                    return false
                }
                do {
                    return try packDots() && pack(Row(name: entry.name, id: entry.id, kind: entry.kind, nextCookie: entry.cookie + dotCount))
                } catch {
                    failure = error
                    return false
                }
            }
            if let failure {
                throw failure
            }
            guard !stale, !isStale(current) else {
                throw FSError(.invalidDirectoryCookie)
            }
            if !full {
                _ = try packDots()
            }
            return directoryVerifier(current)
        }
    }

    private func dotRows(of directory: UInt64) throws -> [Row] {
        [
            Row(name: ".", id: directory, kind: UInt32(MNTR_DIRECTORY), nextCookie: 1),
            Row(name: "..", id: try parent(of: directory), kind: UInt32(MNTR_DIRECTORY), nextCookie: dotCount),
        ]
    }
}
