/// Tasks that wait for a change of their owner. A waiter whose task is cancelled stops waiting and throws.
@MainActor final class Waiters {
    private var nextID = 0
    private var parked: [Int: CheckedContinuation<Void, Never>] = [:]

    /// Returns after the next `wakeAll()`; throws `CancellationError` when the task is (or gets) cancelled.
    func wait() async throws {
        let id = nextID
        nextID += 1
        await withTaskCancellationHandler {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                if Task.isCancelled {
                    continuation.resume()
                } else {
                    parked[id] = continuation
                }
            }
        } onCancel: {
            Task { @MainActor [self] in wake(id) }
        }
        try Task.checkCancellation()
    }

    func wakeAll() {
        let all = parked
        parked = [:]
        for continuation in all.values { continuation.resume() }
    }

    private func wake(_ id: Int) { parked.removeValue(forKey: id)?.resume() }
}
