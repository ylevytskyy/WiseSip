import AVFoundation
import CoreVideo
import Foundation
import Testing

@testable import WiseSip

/// Who gets a picture of the shared camera is settled when it arrives, and checked again when it is pushed.

/// A core that keeps the pictures (by their rotation) it is given; one of them can stand still in its push.
private final class Core: CoreBridging, @unchecked Sendable {
    let inner = FakeCore()
    private let lock = NSLock()
    private var taken: [Int] = []
    private var stalling: Int?, reached = false
    private var onPush: (@Sendable () -> Void)?
    var pictures: [Int] { lock.withLock { taken } }
    var isStalled: Bool { lock.withLock { reached } }
    func whenPushed(_ body: @escaping @Sendable () -> Void) { lock.withLock { onPush = body } }
    func stall(at item: Int) { lock.withLock { stalling = item } }
    func goOn() { lock.withLock { stalling = nil } }
    var events: AsyncStream<CoreEvent> { inner.events }
    var inputs: AsyncStream<CoreInput> { inner.inputs }
    var onAudio: CoreAudioHandler?
    var onVideo: CoreVideoHandler?
    func dial(_ target: String, video: Bool) throws(PhoneError) -> UInt64 { 1 }
    func answer(call: UInt64, video: Bool) throws(PhoneError) {}
    func decline(call: UInt64) throws(PhoneError) {}
    func hangUp(call: UInt64) throws(PhoneError) {}
    func hold(call: UInt64) throws(PhoneError) {}
    func resume(call: UInt64) throws(PhoneError) {}
    func sendDTMF(call: UInt64, digits: String) throws(PhoneError) {}
    func setMuted(_ muted: Bool) throws(PhoneError) {}
    func setCameraEnabled(_ enabled: Bool) throws(PhoneError) {}
    func setInputs(audio: CoreAudioInput, video: CoreVideoInput) {}
    func pushVideo(_ pixelBuffer: CVPixelBuffer, rotation: Int) throws(PhoneError) {
        if lock.withLock({ stalling == rotation }) {
            lock.withLock { reached = true }
            for _ in 0..<3000 where lock.withLock({ stalling == rotation }) { usleep(1000) }
        }
        lock.withLock { onPush }?()
        lock.withLock { taken.append(rotation) }
    }
    func stats(call: UInt64) async -> CallStats? { nil }
    func stop() async { await inner.stop() }
}

private final class Flag: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false
    var on: Bool { get { lock.withLock { value } } set { lock.withLock { value = newValue } } }
}

private func picture() -> CVPixelBuffer {
    var buffer: CVPixelBuffer?
    CVPixelBufferCreate(nil, 16, 16, kCVPixelFormatType_32BGRA, nil, &buffer)
    return buffer!
}

/// Runs `body` on a thread of its own and waits for it without holding a thread of the tests.
private func onAThread(_ body: @escaping @Sendable () -> Void) async {
    await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
        Thread {
            body()
            done.resume()
        }.start()
    }
}

@MainActor private func until(_ condition: @MainActor () -> Bool) async {
    for _ in 0..<600 where !condition() { try? await Task.sleep(for: .milliseconds(5)) }
}

@MainActor @Suite struct PictureSinksTests {
    private let sinks = PictureSinks()
    private let coreA = Core(), coreB = Core()
    private let a: Phone, b: Phone

    init() {
        a = Phone(core: coreA)
        b = Phone(core: coreB)
        sinks.add(a)
        sinks.add(b)
    }

    /// A picture that arrived in one call of a phone and is pushed only after a change never reaches that phone, also if
    /// it is in again (with its next call, or the same one); the phones that stayed get it, one that came in does not.
    @Test(arguments: ["out", "next call", "same call again", "removed and added again", "all closed"])
    func aPictureIsNotPushedToAPhoneThatChangedSinceItArrived(change: String) throws {
        sinks.allow(a, for: 1)
        if change != "out" { sinks.allow(b, for: 1) }
        let push = try #require(sinks.taker())
        switch change {
        case "out":
            sinks.allow(a, for: nil)
            sinks.allow(b, for: 1)
        case "next call": sinks.allow(a, for: 2)
        case "same call again":
            sinks.allow(a, for: nil)
            sinks.allow(a, for: 1)
        case "removed and added again":
            sinks.remove(a)
            sinks.add(a)
            sinks.allow(a, for: 1)
        default: sinks.closeAll()
        }
        push(picture(), 7)
        #expect(coreA.pictures == [])
        #expect(coreB.pictures == (change == "out" || change == "all closed" ? [] : [7]))
        // What arrives now goes to whoever may have it now.
        sinks.taker()?(picture(), 8)
        #expect(coreA.pictures == (change == "out" || change == "all closed" ? [] : [8]))
        #expect(coreB.pictures.last == (change == "all closed" ? nil : 8))
    }

    /// The check is made after every wait, in one step with the push: once a change has returned, nothing that arrived
    /// before it is pushed. (Four threads deliver and wait for each other, while a fifth gives and takes the permission, in
    /// place of the main actor: they fight for the lock, and other tests that measure time run beside this one.)
    @Test func noPictureOutlivesThePermissionItArrivedUnder() async {
        let stop = Flag(), out = Flag(), late = Flag(), finished = [Flag(), Flag(), Flag(), Flag()]
        out.on = true
        coreA.whenPushed {
            sched_yield()
            if out.on { late.on = true }
        }
        let (sinks, coreA, a) = (sinks, coreA, a)
        for done in finished {
            Thread {
                let image = picture()
                while !stop.on {
                    sinks.taker()?(image, 1)
                    sched_yield()  // a turn for the thread that takes the permission away
                }
                done.on = true
            }.start()
        }
        await onAThread {
            for round in 0..<400 {
                out.on = false
                sinks.allow(a, for: 1)
                if round % 4 == 0 { usleep(1000) } else { sched_yield() }
                sinks.allow(a, for: nil)
                out.on = true
            }
            stop.on = true
            while !finished.allSatisfy({ $0.on }) { usleep(1000) }
        }
        #expect(coreA.pictures.count > 100, "\(coreA.pictures.count) pushes")
        #expect(!late.on, "a picture outlived its permission")
    }

    /// In an `Accounts`: a phone whose newer call takes over (with no moment between) does not get, in that call, a picture
    /// that arrived in the one before; the other phone does.
    @Test func aPictureOfOneCallIsNotPushedInTheNextOneOfTheSamePhone() async throws {
        try #require(DeviceHooks.guardIsOn)
        let coreA = Core(), coreB = Core(), cores = [coreA, coreB]  // (the suite's phones read the events of theirs)
        let accounts = Accounts(
            bridge: FakeBridge(), media: .automatic,
            drivers: MediaDrivers(audio: { SilentAudio() }, camera: { SilentCamera() })
        ) { account throws(PhoneError) in account.user == "A" ? cores[0] : cores[1] }
        let first = try accounts.add(Phone.Account(user: "A", password: "x", domain: "pbx.test"))
        let second = try accounts.add(Phone.Account(user: "B", password: "x", domain: "pbx.test"))
        for core in cores {
            core.inner.send(.call(.created, .fake(id: 1, direction: .incoming, state: .active, video: true)))
        }
        await until { first.calls.count == 1 && second.calls.count == 1 }
        let push = try #require(accounts.pictures.taker())
        coreA.inner.send(.call(.created, .fake(id: 2, direction: .incoming, state: .active, video: true)))
        await until { first.calls.count == 2 }
        push(picture(), 7)
        #expect(coreA.pictures == [] && coreB.pictures == [7])
        let next = try #require(accounts.pictures.taker())
        next(picture(), 8)
        #expect(coreA.pictures == [8] && coreB.pictures == [7, 8])
        _ = await accounts.stop()
    }

    /// The same permission given again (every event does that) is no change.
    @Test func thePermissionGivenAgainChangesNothing() throws {
        sinks.allow(a, for: 1)
        let push = try #require(sinks.taker())
        sinks.allow(a, for: 1)
        push(picture(), 7)
        #expect(coreA.pictures == [7])
        sinks.allow(a, for: nil)
        #expect(sinks.taker() == nil, "nobody may have a picture")
    }

    /// The check for each phone is made after the push to the one before it. A change waits for the picture that is under
    /// way, and none of it follows; a permission that changes nothing, and a new picture's arrival, wait for nothing.
    @Test(arguments: ["allow", "remove", "close all"])
    func aChangeWaitsForThePictureUnderWayAndNothingElseDoes(change: String) async throws {
        sinks.allow(a, for: 1)
        sinks.allow(b, for: 1)
        coreA.stall(at: 7)
        let first = try #require(sinks.taker()), returned = Flag(), changed = Flag()
        let (sinks, a, b, coreA, coreB) = (sinks, a, b, coreA, coreB)
        Thread {
            first(picture(), 7)
            returned.on = true
        }.start()
        await until { coreA.isStalled }
        sinks.allow(a, for: 1)
        let waiting = try #require(sinks.taker())
        #expect(!returned.on, "the push is still under way")
        Thread {
            switch change {
            case "allow": sinks.allow(b, for: nil)
            case "remove": sinks.remove(b)
            default: sinks.closeAll()
            }
            changed.on = true
        }.start()
        try await Task.sleep(for: .milliseconds(60))
        #expect(!changed.on && coreB.pictures == [], "the change did not wait")
        coreA.goOn()
        await until { changed.on && returned.on }
        #expect(changed.on && coreA.pictures == [7] && coreB.pictures == [7])
        waiting(picture(), 8)
        #expect(coreB.pictures == [7] && coreA.pictures == (change == "close all" ? [7] : [7, 8]))
        withExtendedLifetime((a, b)) {}
    }
}
