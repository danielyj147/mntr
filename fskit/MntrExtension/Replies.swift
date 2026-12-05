func respond(_ reply: ((any Error)?) -> Void, _ body: () throws -> Void) {
    do {
        try body()
        reply(nil)
    } catch {
        reply(error)
    }
}

func respond<Value>(_ reply: (Value?, (any Error)?) -> Void, _ body: () throws -> Value) {
    do {
        reply(try body(), nil)
    } catch {
        reply(nil, error)
    }
}

func respond<First, Second>(_ reply: (First?, Second?, (any Error)?) -> Void, _ body: () throws -> (First, Second)) {
    do {
        let (first, second) = try body()
        reply(first, second, nil)
    } catch {
        reply(nil, nil, error)
    }
}

func respond<Value>(_ reply: (Value, (any Error)?) -> Void, failing fallback: Value, _ body: () throws -> Value) {
    do {
        reply(try body(), nil)
    } catch {
        reply(fallback, error)
    }
}
