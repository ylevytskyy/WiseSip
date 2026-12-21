import CoreVideo
import Foundation
import Testing

@testable import WiseSip

private final class StubPicture: CorePicture {
    let width = 4
    let height = 4
    func copyNV12(into buffer: CVPixelBuffer) -> Bool { false }
}

/// Counts what a consumer of `call.videoFrames` receives.
private final class Received: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    private var finishedFlag = false
    var value: Int { lock.withLock { count } }
    var finished: Bool { lock.withLock { finishedFlag } }
    func bump() { lock.withLock { count += 1 } }
    func finish() { lock.withLock { finishedFlag = true } }
}

@MainActor private func consume(_ stream: AsyncStream<VideoFrame>) -> (Task<Void, Never>, Received) {
    let received = Received()
    let task = Task.detached {
        for await _ in stream { received.bump() }
        received.finish()
    }
    return (task, received)
}

/// Sends a picture every few milliseconds until `done` or the time is up.
@MainActor private func feed(_ call: Call, until done: () -> Bool) async {
    for _ in 0..<400 where !done() {
        call.videoSink.yield(VideoFrame(core: StubPicture()))
        try? await Task.sleep(for: .milliseconds(5))
    }
}

@MainActor @Suite struct VideoFramesTests {
    private func makeCall() -> Call {
        Call(id: 1, direction: .outgoing, remote: "1002", state: .active, hasVideo: true, core: FakeCore())
    }

    @Test func aSecondConsumerStillGetsPicturesAfterTheFirstWasCancelled() async {
        let call = makeCall()
        let (first, firstGot) = consume(call.videoFrames)
        await feed(call) { firstGot.value > 0 }
        #expect(firstGot.value > 0)
        // The first consumer goes away, like a VideoView that is dismantled when the remote holds.
        first.cancel()
        await first.value

        let (second, secondGot) = consume(call.videoFrames)
        await feed(call) { secondGot.value > 0 }
        second.cancel()
        #expect(secondGot.value > 0, "the stream died with its first consumer")
    }

    @Test func twoConsumersAtOnceEachGetThePictures() async {
        let call = makeCall()
        let (a, gotA) = consume(call.videoFrames)
        let (b, gotB) = consume(call.videoFrames)
        await feed(call) { gotA.value > 0 && gotB.value > 0 }
        a.cancel()
        b.cancel()
        #expect(gotA.value > 0 && gotB.value > 0)
    }

    @Test func theStreamsFinishWhenTheCallEndsAndALateOneIsFinished() async {
        let call = makeCall()
        let (task, got) = consume(call.videoFrames)
        var over = CoreCallInfo.fake(id: 1, direction: .outgoing, state: .ended, end: .remoteHangup)
        over.state = .ended
        call.apply(over)
        await task.value
        #expect(got.finished)
        let (late, lateGot) = consume(call.videoFrames)
        await late.value
        #expect(lateGot.finished)
    }
}
