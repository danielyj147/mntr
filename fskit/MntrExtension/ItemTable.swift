import Synchronization

final class ItemTable {
    private struct Slot {
        weak var item: MntrItem?
    }

    private struct State {
        var slots: [UInt64: Slot] = [:]
        var sweepAt = 1024
    }

    private let state = Mutex(State())

    func item(_ id: UInt64) -> MntrItem {
        state.withLock { state in
            if let item = state.slots[id]?.item {
                return item
            }
            let item = MntrItem(id: id)
            state.slots[id] = Slot(item: item)
            if state.slots.count >= state.sweepAt {
                state.slots = state.slots.filter { $0.value.item != nil }
                state.sweepAt = max(1024, state.slots.count * 2)
            }
            return item
        }
    }
}
