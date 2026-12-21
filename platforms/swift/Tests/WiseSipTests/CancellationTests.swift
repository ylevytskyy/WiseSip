import Foundation
import Testing

@testable import WiseSip

private final class Finished: @unchecked Sendable {
    private let lock = NSLock()
    private var result: Result<Void, Error>?
    var value: Result<Void, Error>? { lock.withLock { result } }
    func set(_ new: Result<Void, Error>) { lock.withLock { result = new } }
}

/// How `task` ended, or nil when it was still waiting after `milliseconds` (a task that never ends is left).
private func outcome(of task: Task<Void, Error>, within milliseconds: Int = 1000) async -> Result<Void, Error>? {
    let finished = Finished()
    Task.detached { finished.set(await task.result) }
    for _ in 0..<(milliseconds / 5) {
        if let result = finished.value { return result }
        try? await Task.sleep(for: .milliseconds(5))
    }
    return finished.value
}

private func isCancellation(_ result: Result<Void, Error>?) -> Bool {
    if case .failure(let error)? = result { return error is CancellationError }
    return false
}

@MainActor @Suite struct CancellationTests {
    private func makeCall(_ core: FakeCore = FakeCore()) -> Call {
        Call(id: 1, direction: .outgoing, remote: "1002", state: .calling, hasVideo: false, core: core)
    }

    @Test func aCancelledConnectedThrowsCancellationError() async {
        let call = makeCall()
        let waiting = Task { @MainActor in try await call.connected() }
        try? await Task.sleep(for: .milliseconds(50))
        waiting.cancel()
        let result = await outcome(of: waiting)
        #expect(isCancellation(result), "connected() ended as \(String(describing: result))")
    }

    @Test func aCancelledEndedThrowsCancellationError() async {
        let call = makeCall()
        let waiting = Task { @MainActor in _ = try await call.ended() }
        try? await Task.sleep(for: .milliseconds(50))
        waiting.cancel()
        let result = await outcome(of: waiting)
        #expect(isCancellation(result), "ended() ended as \(String(describing: result))")
    }

    @Test func aWaitThatStartsAlreadyCancelledThrowsAtOnce() async {
        let call = makeCall()
        let waiting = Task { @MainActor in
            withUnsafeCurrentTask { $0?.cancel() }
            try await call.connected()
        }
        let result = await outcome(of: waiting)
        #expect(isCancellation(result), "connected() ended as \(String(describing: result))")
    }

    @Test func aCancelledRegisterThrowsCancellationErrorAndStopsThePhone() async {
        let core = FakeCore()
        let phone = Phone(core: core)
        let waiting = Task { @MainActor in _ = try await Phone.registered(phone) }
        try? await Task.sleep(for: .milliseconds(50))
        waiting.cancel()
        let result = await outcome(of: waiting)
        #expect(isCancellation(result), "register ended as \(String(describing: result))")
        #expect(core.commands.contains(.stop), "the half-made phone was not stopped")
    }

    @Test func aCancelledDialStopsWaitingToo() async throws {
        let core = FakeCore()
        let phone = Phone(core: core)
        let waiting = Task { @MainActor in _ = try await phone.dial("1002") }
        try? await Task.sleep(for: .milliseconds(50))
        waiting.cancel()
        let result = await outcome(of: waiting)
        #expect(isCancellation(result), "dial ended as \(String(describing: result))")
    }
}
