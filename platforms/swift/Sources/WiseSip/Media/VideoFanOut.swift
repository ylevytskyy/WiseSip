import Foundation

/// The one place the Core's pictures of a call arrive, and any number of streams that read them. A consumer
/// that goes away (a view that is dismantled) ends only its own stream; the next `stream()` is a live one.
final class VideoFanOut: @unchecked Sendable {
    private let lock = NSLock()
    private var subscribers: [Int: AsyncStream<VideoFrame>.Continuation] = [:]
    private var nextID = 0
    private var finished = false

    /// A stream of the pictures from now on, newest wins; finished at once when the call is over.
    func stream() -> AsyncStream<VideoFrame> {
        let (stream, continuation) = AsyncStream.makeStream(
            of: VideoFrame.self, bufferingPolicy: .bufferingNewest(1))
        let id: Int? = lock.withLock {
            if finished { return nil }
            defer { nextID += 1 }
            subscribers[nextID] = continuation
            return nextID
        }
        guard let id else {
            continuation.finish()
            return stream
        }
        continuation.onTermination = { [weak self] _ in
            self?.lock.withLock { _ = self?.subscribers.removeValue(forKey: id) }
        }
        return stream
    }

    func yield(_ frame: VideoFrame) {
        let current = lock.withLock { Array(subscribers.values) }
        for subscriber in current { subscriber.yield(frame) }
    }

    func finish() {
        let current: [AsyncStream<VideoFrame>.Continuation] = lock.withLock {
            finished = true
            defer { subscribers = [:] }
            return Array(subscribers.values)
        }
        for subscriber in current { subscriber.finish() }
    }
}
