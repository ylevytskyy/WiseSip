import AVFoundation
import CoreVideo
import Foundation
import Testing

@testable import WiseSip

private let server = TestServer.current
private let serverNote: Comment = "run through scripts/with-testproxy.sh to set WISESIP_TEST_SERVER"

// MARK: Fakes and helpers

private final class Counter: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    var value: Int { lock.withLock { count } }
    func bump() { lock.withLock { count += 1 } }
}

/// A speaker and microphone that only count what they are asked.
private final class FakeAudio: AudioDriving, @unchecked Sendable {
    private let lock = NSLock()
    private var starts: [Bool] = []
    private var stopCount = 0
    private var samples: [[Int16]] = []
    var denyMicrophone = false

    /// The `microphone` argument of each start that succeeded.
    var started: [Bool] { lock.withLock { starts } }
    var stops: Int { lock.withLock { stopCount } }
    var played: [[Int16]] { lock.withLock { samples } }

    func start(microphone: Bool, into sink: @escaping MicrophoneSink) async throws {
        if microphone && denyMicrophone { throw AudioIOError.microphoneAccessDenied }
        lock.withLock { starts.append(microphone) }
    }

    func stop() { lock.withLock { stopCount += 1 } }
    func play(_ played: [Int16]) { lock.withLock { samples.append(played) } }
}

private final class FakeCamera: CameraDriving, @unchecked Sendable {
    private let lock = NSLock()
    private var startCount = 0
    private var stopCount = 0
    var starts: Int { lock.withLock { startCount } }
    var stops: Int { lock.withLock { stopCount } }
    var session: AVCaptureSession? { nil }

    func start(into sink: @escaping FrameSink) async throws { lock.withLock { startCount += 1 } }
    func stop() { lock.withLock { stopCount += 1 } }
}

private func fakeDrivers(_ audio: FakeAudio = FakeAudio(), _ camera: FakeCamera = FakeCamera()) -> MediaDrivers {
    MediaDrivers(audio: { audio }, camera: { camera })
}

@MainActor private func settle(_ until: @MainActor () -> Bool = { false }) async {
    for _ in 0..<400 {
        if until() { return }
        try? await Task.sleep(for: .milliseconds(5))
    }
}

/// The two phones of the live tests. The testproxy takes any name; the other suites register `a` and `b`,
/// `3a` and `3b` at the same time, so these get names of their own. The PBX has only its two accounts.
private func liveUsers(_ server: TestServer) -> (TestServer.User, TestServer.User) {
    guard server.kind == "testproxy" else { return (server.a, server.b) }
    return (
        TestServer.User(name: "5" + server.a.name, password: server.a.password),
        TestServer.User(name: "5" + server.b.name, password: server.b.password)
    )
}

/// A phone on a real core with fake devices (the tests must not play through the speaker), registered.
@MainActor private func registeredPhone(_ user: TestServer.User, _ server: TestServer, media: MediaOptions) async throws
    -> Phone
{
    let config = CoreConfig(user: user.name, password: user.password, domain: server.host, port: server.port)
    let phone = Phone(core: try CoreBridge(config: config), media: media, drivers: fakeDrivers())
    await settle { phone.registration != .registering }
    let isRegistered: Bool
    if case .registered = phone.registration { isRegistered = true } else { isRegistered = false }
    try #require(isRegistered, "registration: \(phone.registration)")
    return phone
}

/// A calls B: B answers from `incomingCalls`; both calls are returned once A's `dial` is.
@MainActor private func connect(_ a: Phone, to b: Phone, name: String, video: Bool = true) async throws -> (Call, Call) {
    let answering = Task { @MainActor () -> Call? in
        for await call in b.incomingCalls {
            try call.answer(video: video)
            return call
        }
        return nil
    }
    let callA = try await a.dial(name, video: video)
    let callB = try #require(await answering.value)
    try await callB.connected()
    return (callA, callB)
}

/// The pictures of one call: how many, and the newest.
@MainActor private final class FrameLog {
    private(set) var count = 0
    private(set) var newest: VideoFrame?
    private var task: Task<Void, Never>?

    init(_ call: Call) {
        let frames = call.videoFrames
        task = Task { @MainActor [self] in
            for await frame in frames {
                count += 1
                newest = frame
            }
        }
    }

    deinit { task?.cancel() }
}

/// The mean of the luma of the left and the right half of an NV12 buffer.
private func lumaHalves(_ buffer: CVPixelBuffer) -> (left: Double, right: Double, min: UInt8, max: UInt8) {
    CVPixelBufferLockBaseAddress(buffer, .readOnly)
    defer { CVPixelBufferUnlockBaseAddress(buffer, .readOnly) }
    let width = CVPixelBufferGetWidthOfPlane(buffer, 0)
    let height = CVPixelBufferGetHeightOfPlane(buffer, 0)
    let stride = CVPixelBufferGetBytesPerRowOfPlane(buffer, 0)
    let base = CVPixelBufferGetBaseAddressOfPlane(buffer, 0)!.assumingMemoryBound(to: UInt8.self)
    var left = 0.0, right = 0.0
    var low = UInt8.max, high = UInt8.min
    for row in 0..<height {
        for column in 0..<width {
            let value = base[row * stride + column]
            low = min(low, value)
            high = max(high, value)
            if column < width / 2 { left += Double(value) } else { right += Double(value) }
        }
    }
    let half = Double(width / 2 * height)
    return (left / half, right / half, low, high)
}

/// White on the left half, black on the right, as a pixel buffer `CVPixelBufferCreate` makes (`alignment` pads rows).
private func makeBars(
    width: Int, height: Int, format: OSType, alignment: Int? = nil
) throws -> CVPixelBuffer {
    var attributes: [String: Any] = [:]
    if let alignment { attributes[kCVPixelBufferBytesPerRowAlignmentKey as String] = alignment }
    var made: CVPixelBuffer?
    try #require(CVPixelBufferCreate(nil, width, height, format, attributes as CFDictionary, &made) == kCVReturnSuccess)
    let buffer = try #require(made)
    CVPixelBufferLockBaseAddress(buffer, [])
    defer { CVPixelBufferUnlockBaseAddress(buffer, []) }
    if format == kCVPixelFormatType_32BGRA {
        let base = CVPixelBufferGetBaseAddress(buffer)!.assumingMemoryBound(to: UInt8.self)
        let stride = CVPixelBufferGetBytesPerRow(buffer)
        for row in 0..<height {
            for column in 0..<width {
                let value: UInt8 = column < width / 2 ? 255 : 0
                let at = row * stride + column * 4
                base[at] = value
                base[at + 1] = value
                base[at + 2] = value
                base[at + 3] = 255
            }
        }
    } else {
        let luma = CVPixelBufferGetBaseAddressOfPlane(buffer, 0)!.assumingMemoryBound(to: UInt8.self)
        let lumaStride = CVPixelBufferGetBytesPerRowOfPlane(buffer, 0)
        for row in 0..<height {
            for column in 0..<width { luma[row * lumaStride + column] = column < width / 2 ? 235 : 16 }
        }
        let chroma = CVPixelBufferGetBaseAddressOfPlane(buffer, 1)!.assumingMemoryBound(to: UInt8.self)
        let chromaStride = CVPixelBufferGetBytesPerRowOfPlane(buffer, 1)
        for row in 0..<height / 2 { for column in 0..<width { chroma[row * chromaStride + column] = 128 } }
    }
    return buffer
}

/// 20 ms of a sine, 16-bit mono at `rate`, continuing from `phase` sample frames.
private func sineBuffer(rate: Double, frequency: Double, start: Int, frames: Int) throws -> AVAudioPCMBuffer {
    let format = try #require(AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: rate, channels: 1, interleaved: true))
    let buffer = try #require(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frames)))
    buffer.frameLength = AVAudioFrameCount(frames)
    let data = try #require(buffer.int16ChannelData)
    for index in 0..<frames {
        data[0][index] = Int16(8000 * sin(2 * .pi * frequency * Double(start + index) / rate))
    }
    return buffer
}

/// How late the test's own sender was, push by push.
private final class Lateness: @unchecked Sendable {
    private let lock = NSLock()
    private var all: [Double] = []
    func add(_ value: Double) { lock.withLock { all.append(value) } }
    var values: [Double] { lock.withLock { all } }
}

private final class AudioLog: @unchecked Sendable {
    private let lock = NSLock()
    private var all: [Int16] = []
    private var seenRates: Set<Double> = []
    private var bufferCount = 0

    func add(_ buffer: AVAudioPCMBuffer) {
        guard let data = buffer.int16ChannelData else { return }
        lock.withLock {
            all.append(contentsOf: UnsafeBufferPointer(start: data[0], count: Int(buffer.frameLength)))
            seenRates.insert(buffer.format.sampleRate)
            bufferCount += 1
        }
    }

    var samples: [Int16] { lock.withLock { all } }
    var rates: Set<Double> { lock.withLock { seenRates } }
    var buffers: Int { lock.withLock { bufferCount } }
}

/// What a received tone is, judged apart: its pitch over the time the tone is there, and the gaps of silence inside it.
/// The pitch is by zero crossings (rising crossings through a dead zone of +-1000) between the first and the last loud
/// sample, 200 ms trimmed off each end, over the samples that are not in a gap. A gap is a run of at least 5 ms with no
/// sample outside the dead zone (a sine of 8000 never rests that long: it leaves the zone within 0.1 ms).
struct ToneReport: Equatable {
    var pitch: Double
    /// The lengths of the gaps, in seconds.
    var gaps: [Double]
    /// The window that was judged, in seconds.
    var span: Double
    var longestGap: Double { gaps.max() ?? 0 }
    var silence: Double { gaps.reduce(0, +) }
}

func analyseTone(_ samples: [Int16], rate: Double) -> ToneReport? {
    guard let first = samples.firstIndex(where: { abs(Int($0)) > 1000 }),
        let last = samples.lastIndex(where: { abs(Int($0)) > 1000 })
    else { return nil }
    let trim = Int(rate * 0.2)
    guard last - first > 2 * trim + Int(rate * 0.5) else { return nil }
    let window = samples[(first + trim)...(last - trim)]
    let minimumGap = Int(rate * 0.005)
    var high = false
    var crossings = 0
    var quiet = 0
    var gapSamples = 0
    var gaps: [Double] = []
    func endRun() {
        if quiet >= minimumGap {
            gaps.append(Double(quiet) / rate)
            gapSamples += quiet
        }
        quiet = 0
    }
    for sample in window {
        if abs(Int(sample)) <= 1000 {
            quiet += 1
        } else {
            endRun()
        }
        if !high, sample > 1000 {
            high = true
            crossings += 1
        } else if high, sample < -1000 {
            high = false
        }
    }
    endRun()
    let voiced = Double(window.count - gapSamples) / rate
    guard voiced > 0.3 else { return nil }
    return ToneReport(pitch: Double(crossings) / voiced, gaps: gaps, span: Double(window.count) / rate)
}

/// The judgement of a pushed tone. The pitch is that of the voiced samples, so a stall does not lower it: a wrong pitch
/// fails at 20 Hz. Silence is let through only when the sender was late, and by as much as was measured:
/// `senderLateness` holds, for every push, how much longer than 20 ms it came after the one before. Several late pushes
/// in a row are one gap at the receiver, so the silence is judged in all: at most the sender's total lateness plus one
/// frame (20 ms, what the receiver pads in), and only when the sender was late by 10 ms or more in all. With a sender
/// that was not late, nothing is let through: a single lost frame fails, as does every gap or loss of a sender that was
/// on time.
func toneProblem(_ report: ToneReport, hz: Double, senderLateness: [Double]) -> String? {
    if abs(report.pitch - hz) > 20 { return "pitch \(report.pitch) Hz, wanted \(hz) Hz" }
    let late = senderLateness.reduce(0, +)
    let allowed = late >= 0.010 ? late + 0.020 + 0.001 : 0
    if report.silence > allowed {
        return "\(report.silence) s of silence in gaps \(report.gaps), the sender was late by \(late) s in all (allowed \(allowed) s)"
    }
    return nil
}

@Suite struct ToneJudgementTests {
    private func tone(_ hz: Double, seconds: Double, gaps: [(at: Double, length: Double)] = [], lostFrames: [Int] = []) -> [Int16] {
        let rate = 48000.0
        var samples = (0..<Int(seconds * rate)).map { Int16(8000 * sin(2 * .pi * hz * Double($0) / rate)) }
        for gap in gaps {
            for index in Int(gap.at * rate)..<min(samples.count, Int((gap.at + gap.length) * rate)) { samples[index] = 0 }
        }
        for frame in lostFrames where (frame + 1) * 960 <= samples.count {
            for index in frame * 960..<(frame + 1) * 960 { samples[index] = 0 }
        }
        return samples
    }

    private func judge(_ samples: [Int16], lateness: [Double] = [], hz: Double = 440) throws -> String? {
        let report = try #require(analyseTone(samples, rate: 48000))
        return toneProblem(report, hz: hz, senderLateness: lateness)
    }

    @Test func aCleanToneAndStallsThatTheSenderCausedPass() throws {
        #expect(try judge(tone(440, seconds: 2.5)) == nil)
        // The forced 150 ms sender stall: the sender was 150 ms late, the receiver padded 150 ms (and a frame at most).
        #expect(try judge(tone(440, seconds: 2.5, gaps: [(1.0, 0.150)]), lateness: [0.150]) == nil)
        #expect(try judge(tone(440, seconds: 2.5, gaps: [(1.0, 0.170)]), lateness: [0.150]) == nil, "one frame more is allowed")
        // Two stalls, two late pushes; and several late pushes in a row that became one gap at the receiver.
        #expect(try judge(tone(440, seconds: 2.5, gaps: [(0.8, 0.085), (1.5, 0.085)]), lateness: [0.085, 0.080]) == nil)
        #expect(
            try judge(
                tone(440, seconds: 2.5, gaps: [(0.5, 0.02), (1.0, 0.14), (1.6, 0.02)]),
                lateness: [0.014, 0.015, 0.059, 0.022, 0.019, 0.046, 0.012, 0.011, 0.024, 0.033]) == nil)
        // Jitter below 10 ms is no lateness, and no gap either.
        #expect(try judge(tone(440, seconds: 2.5), lateness: [0.004, 0.006]) == nil)
    }

    @Test func everyOtherGapAndLossFails() throws {
        let fifth = try judge(tone(440, seconds: 2.5, lostFrames: Array(stride(from: 12, to: 120, by: 5))))
        #expect(fifth != nil, "one frame in five lost passed")
        let tenth = try judge(tone(440, seconds: 2.5, lostFrames: Array(stride(from: 12, to: 120, by: 10))))
        #expect(tenth != nil, "one frame in ten lost passed")
        #expect(try judge(tone(440, seconds: 2.5, lostFrames: [60])) != nil, "a single lost frame passed")
        #expect(try judge(tone(440, seconds: 2.5, gaps: [(1.0, 0.280)])) != nil, "a gap of 280 ms with no late sender passed")
        // A stall longer than the sender's lateness explains, and two gaps for one late push.
        #expect(try judge(tone(440, seconds: 2.5, gaps: [(1.0, 0.280)]), lateness: [0.150]) != nil)
        #expect(try judge(tone(440, seconds: 2.5, gaps: [(0.8, 0.150), (1.5, 0.150)]), lateness: [0.150]) != nil)
        // The wrong pitch fails whatever else.
        #expect(try judge(tone(500, seconds: 2.5)) != nil, "a tone of 500 Hz passed as 440 Hz")
    }
}

// MARK: Tests

@Suite(.serialized) struct MediaTests {
    @MainActor @Test(.enabled(if: server != nil, serverNote))
    func twoSyntheticPhonesSeeEachOthersPictures() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server)
        let a = try await registeredPhone(userA, server, media: .synthetic)
        let b = try await registeredPhone(userB, server, media: .synthetic)
        let (callA, callB) = try await connect(a, to: b, name: userB.name)
        let logA = FrameLog(callA)
        let logB = FrameLog(callB)
        try await Task.sleep(for: .seconds(3))

        for (name, log) in [("A", logA), ("B", logB)] {
            #expect(log.count >= 10, "\(name) got \(log.count) pictures in 3 s")
            let frame = try #require(log.newest, "\(name) got no picture")
            #expect(frame.width == 640 && frame.height == 480)
            let buffer = try #require(frame.makePixelBuffer(), "\(name): no pixel buffer")
            #expect(CVPixelBufferGetPixelFormatType(buffer) == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange)
            #expect(CVPixelBufferGetWidth(buffer) == 640 && CVPixelBufferGetHeight(buffer) == 480)
            let luma = lumaHalves(buffer)
            #expect(luma.min < luma.max, "\(name): the luma is uniform (\(luma.min))")
            print("MEDIA \(name) pictures=\(log.count) luma=\(luma.min)...\(luma.max)")
        }
        await a.stop()
        await b.stop()
    }

    @MainActor @Test(
        .enabled(if: server != nil, serverNote),
        arguments: [
            (UInt32(kCVPixelFormatType_32BGRA), 1280, 720, 0),
            (UInt32(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange), 1296, 720, 128),
        ])
    func colourBarsPushedAsPixelBuffersReachTheOtherSide(format: UInt32, width: Int, height: Int, alignment: Int) async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server)
        let a = try await registeredPhone(userA, server, media: .custom)
        let b = try await registeredPhone(userB, server, media: .synthetic)
        let (_, callB) = try await connect(a, to: b, name: userB.name)
        let log = FrameLog(callB)
        let bars = try makeBars(width: width, height: height, format: format, alignment: alignment == 0 ? nil : alignment)
        let rejected = Counter()
        let pushing = Task.detached {
            let clock = ContinuousClock()
            let began = clock.now
            for index in 0..<30 {
                try await clock.sleep(until: began + .milliseconds(index * 1000 / 15))
                if a.pushVideo(bars, rotation: 0) != nil { rejected.bump() }
            }
        }
        try await pushing.value
        try await Task.sleep(for: .milliseconds(300))

        let frame = try #require(log.newest, "B got no picture")
        let buffer = try #require(frame.makePixelBuffer())
        let luma = lumaHalves(buffer)
        print("MEDIA bars \(width)x\(height) format \(format): left=\(luma.left) right=\(luma.right) pictures=\(log.count) refused=\(rejected.value)")
        #expect(rejected.value == 0)
        #expect(luma.left > luma.right + 100, "left \(luma.left), right \(luma.right)")
        await a.stop()
        await b.stop()
    }

    @MainActor @Test(.enabled(if: server != nil, serverNote))
    func aPushedSineArrivesAtTheOtherSideAs440Hz() async throws {
        let server = try #require(server)
        let (userA, userB) = liveUsers(server)
        let a = try await registeredPhone(userA, server, media: .custom)
        let b = try await registeredPhone(userB, server, media: .synthetic)
        let heard = AudioLog()
        b.onAudio = { heard.add($0) }
        _ = try await connect(a, to: b, name: userB.name, video: false)
        let rejected = Counter()
        let lateness = Lateness()
        let pushing = Task.detached {
            let clock = ContinuousClock()
            let began = clock.now
            var previous: ContinuousClock.Instant?
            for index in 0..<100 {
                try await clock.sleep(until: began + .milliseconds(index * 20))
                let buffer = try sineBuffer(rate: 48000, frequency: 440, start: index * 960, frames: 960)
                let now = clock.now
                // How much longer than 20 ms this push came after the one before: what the receiver may pad as silence.
                if let previous { lateness.add(max(0, Double((now - previous) / .milliseconds(1)) / 1000 - 0.020)) }
                previous = now
                if a.pushAudio(buffer) != nil { rejected.bump() }
            }
        }
        try await pushing.value
        try await Task.sleep(for: .milliseconds(300))

        #expect(rejected.value == 0)
        #expect(heard.rates == [48000], "rates \(heard.rates)")
        let report = try #require(analyseTone(heard.samples, rate: 48000), "no tone in \(heard.buffers) buffers")
        print("MEDIA tone \(report.pitch) Hz in \(heard.buffers) buffers, gaps \(report.gaps)")
        let problem = toneProblem(report, hz: 440, senderLateness: lateness.values)
        #expect(problem == nil, "\(problem ?? "") (sender lateness \(lateness.values))")
        await a.stop()
        await b.stop()
    }

    @MainActor @Test
    func aVideoCallStartsAndStopsTheDevicesOnceAndTheCameraOnlyWhenEnabled() async throws {
        // A video call: both devices run while it is active.
        let core = FakeCore()
        let audio = FakeAudio()
        let camera = FakeCamera()
        let phone = Phone(core: core, media: .automatic, drivers: fakeDrivers(audio, camera))
        let info = CoreCallInfo.fake(id: 1, direction: .outgoing, state: .calling, video: true)
        core.send(.call(.created, info))
        await settle { phone.calls.count == 1 }
        #expect(audio.started.isEmpty && camera.starts == 0, "nothing runs before the call is active")
        var active = info
        active.state = .active
        active.answered = true
        core.send(.call(.answered, active))
        await settle { audio.started.count == 1 && camera.starts == 1 }
        #expect(audio.started == [true] && camera.starts == 1)
        #expect(audio.stops == 0 && camera.stops == 0)
        var over = active
        over.state = .ended
        over.end = .remoteHangup
        core.send(.call(.ended, over))
        await settle { audio.stops == 1 && camera.stops == 1 }
        try await Task.sleep(for: .milliseconds(50))
        #expect(audio.started.count == 1 && audio.stops == 1)
        #expect(camera.starts == 1 && camera.stops == 1)
        await phone.stop()
        #expect(audio.stops == 1 && camera.stops == 1, "stop() does not stop a device twice")

        // The camera disabled: it never starts; the audio does.
        let core2 = FakeCore()
        let audio2 = FakeAudio()
        let camera2 = FakeCamera()
        let phone2 = Phone(core: core2, media: .automatic, drivers: fakeDrivers(audio2, camera2))
        phone2.isCameraEnabled = false
        core2.send(.call(.created, .fake(id: 1, direction: .outgoing, state: .calling, video: true)))
        core2.send(.call(.answered, .fake(id: 1, direction: .outgoing, state: .active, video: true, answered: true)))
        await settle { audio2.started.count == 1 }
        try await Task.sleep(for: .milliseconds(100))
        #expect(audio2.started == [true] && camera2.starts == 0)
        // Enabled again in the middle of the call: the camera starts then.
        phone2.isCameraEnabled = true
        await settle { camera2.starts == 1 }
        #expect(camera2.starts == 1)
        await phone2.stop()
        await settle { camera2.stops == 1 && audio2.stops == 1 }  // the devices close on their own executors
        #expect(camera2.stops == 1 && audio2.stops == 1)
    }

    @MainActor @Test
    func aCallWithoutVideoAndTheOtherModesRunOnlyWhatTheyNeed() async throws {
        func run(_ mode: MediaOptions, video: Bool) async throws -> (FakeAudio, FakeCamera) {
            let core = FakeCore()
            let audio = FakeAudio()
            let camera = FakeCamera()
            let phone = Phone(core: core, media: mode, drivers: fakeDrivers(audio, camera))
            core.send(.call(.created, .fake(id: 1, direction: .outgoing, state: .calling, video: video)))
            core.send(.call(.answered, .fake(id: 1, direction: .outgoing, state: .active, video: video, answered: true)))
            await settle { phone.activeCall?.state == .active }
            try await Task.sleep(for: .milliseconds(100))
            await phone.stop()
            return (audio, camera)
        }
        let (audioOnly, cameraOnlyAudio) = try await run(.automatic, video: false)
        #expect(audioOnly.started == [true] && cameraOnlyAudio.starts == 0)
        let (synthetic, syntheticCamera) = try await run(.synthetic, video: true)
        #expect(synthetic.started == [false], "synthetic plays only")
        #expect(syntheticCamera.starts == 0)
        let (custom, customCamera) = try await run(.custom, video: true)
        #expect(custom.started.isEmpty && customCamera.starts == 0)
    }

    @MainActor @Test
    func aRefusedMicrophoneLeavesTheCallUpWithThePlayback() async throws {
        let core = FakeCore()
        let audio = FakeAudio()
        audio.denyMicrophone = true
        let phone = Phone(core: core, media: .automatic, drivers: fakeDrivers(audio))
        core.send(.call(.created, .fake(id: 1, direction: .outgoing, state: .calling)))
        core.send(.call(.answered, .fake(id: 1, direction: .outgoing, state: .active, answered: true)))
        await settle { !audio.started.isEmpty }
        #expect(audio.started == [false])
        #expect(phone.activeCall?.state == .active)
        await phone.stop()
    }

    @MainActor @Test
    func theCoresAudioReachesTheSpeakerAndOnAudio() async throws {
        let core = FakeCore()
        let audio = FakeAudio()
        let phone = Phone(core: core, media: .automatic, drivers: fakeDrivers(audio))
        let heard = AudioLog()
        phone.onAudio = { heard.add($0) }
        core.send(.call(.created, .fake(id: 1, direction: .outgoing, state: .calling)))
        core.send(.call(.answered, .fake(id: 1, direction: .outgoing, state: .active, answered: true)))
        await settle { audio.started.count == 1 }
        let samples = (0..<960).map { Int16($0 % 100) }
        let handler = try #require(core.onAudio)
        handler(1, samples, 48000)
        #expect(audio.played == [samples])
        #expect(heard.samples == samples && heard.rates == [48000])
        await phone.stop()
    }

    @Test
    func theMicrophoneConverterChangesOnlyTheSampleFormat() throws {
        let converter = MicrophoneConverter()
        // 44100 Hz stereo floats stay 44100 Hz stereo, now 16-bit and interleaved.
        let stereo = try #require(AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 44100, channels: 2, interleaved: false))
        let input = try #require(AVAudioPCMBuffer(pcmFormat: stereo, frameCapacity: 1024))
        input.frameLength = 1024
        for index in 0..<1024 {
            input.floatChannelData![0][index] = 0.5
            input.floatChannelData![1][index] = -0.25
        }
        let output = try #require(converter.convert(input))
        #expect(output.format.commonFormat == .pcmFormatInt16 && output.format.isInterleaved)
        #expect(output.format.sampleRate == 44100 && output.format.channelCount == 2)
        #expect(output.frameLength >= 1000)
        let data = try #require(output.int16ChannelData)
        let middle = Int(output.frameLength) / 2
        #expect(abs(Int(data[0][middle * 2]) - 16384) <= 2, "left \(data[0][middle * 2])")
        #expect(abs(Int(data[0][middle * 2 + 1]) + 8192) <= 2, "right \(data[0][middle * 2 + 1])")

        // A rate the Core does not list goes to 48000 Hz, mono stays mono.
        let odd = try #require(AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 24000, channels: 1, interleaved: false))
        let quiet = try #require(AVAudioPCMBuffer(pcmFormat: odd, frameCapacity: 480))
        quiet.frameLength = 480
        let converted = try #require(MicrophoneConverter().convert(quiet))
        #expect(converted.format.sampleRate == 48000 && converted.format.channelCount == 1)
        #expect(abs(Int(converted.frameLength) - 960) <= 64, "frames \(converted.frameLength)")
    }

    @Test
    func theSpeakersRingKeepsTheNewestAndPadsWithSilence() {
        let ring = PCMRing(capacity: 4)
        ring.write([1, 2, 3, 4, 5, 6])
        var out = [Float](repeating: 9, count: 6)
        out.withUnsafeMutableBufferPointer { ring.read(into: $0.baseAddress!, count: 6) }
        #expect(out == [3, 4, 5, 6, 0, 0].map { Float($0) / 32768 })
        #expect(ring.count == 0)
    }

    /// Debt T17: what the pixel buffers that are pushed really hold, against what the ABI reads
    /// (`stride * (rows - 1)` plus one row's bytes for each plane); then they go through the Core.
    @Test(.enabled(if: server != nil, serverNote))
    func theBuffersThatArePushedHoldWhatTheABIReads() async throws {
        let server = try #require(server)
        let (user, _) = liveUsers(server)
        let bridge = try CoreBridge(
            config: CoreConfig(user: user.name, password: user.password, domain: server.host, port: server.port))
        defer { Task { await bridge.stop() } }
        let nv12 = OSType(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange)
        let cases: [(String, CVPixelBuffer)] = [
            ("BGRA 1280x720", try makeBars(width: 1280, height: 720, format: kCVPixelFormatType_32BGRA)),
            ("BGRA 1002x562 aligned 64", try makeBars(width: 1002, height: 562, format: kCVPixelFormatType_32BGRA, alignment: 64)),
            ("NV12 1280x720", try makeBars(width: 1280, height: 720, format: nv12)),
            ("NV12 1002x562 aligned 128", try makeBars(width: 1002, height: 562, format: nv12, alignment: 128)),
        ]
        for (name, buffer) in cases {
            try reportAndCheckPlanes(name, buffer)
            try bridge.pushVideo(buffer, rotation: 0)
        }
    }

    #if os(macOS)
    /// The same check on the buffers of the real camera: it opens the device, so it runs only when asked to.
    @Test(.enabled(if: server != nil, serverNote), .enabled(if: TestDevices.real, TestDevices.note))
    func theRealCamerasBuffersHoldWhatTheABIReads() async throws {
        let server = try #require(server)
        let (user, _) = liveUsers(server)
        let bridge = try CoreBridge(
            config: CoreConfig(user: user.name, password: user.password, domain: server.host, port: server.port))
        defer { Task { await bridge.stop() } }
        try await cameraReport(bridge)
    }
    #endif

    private func reportAndCheckPlanes(_ name: String, _ buffer: CVPixelBuffer) throws {
        CVPixelBufferLockBaseAddress(buffer, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(buffer, .readOnly) }
        let planes = max(CVPixelBufferGetPlaneCount(buffer), 1)
        let width = CVPixelBufferGetWidth(buffer)
        let total = CVPixelBufferGetDataSize(buffer)
        var bases: [Int] = []
        for plane in 0..<planes {
            let base = planes == 1 ? CVPixelBufferGetBaseAddress(buffer) : CVPixelBufferGetBaseAddressOfPlane(buffer, plane)
            bases.append(Int(bitPattern: base))
        }
        for plane in 0..<planes {
            let stride = planes == 1 ? CVPixelBufferGetBytesPerRow(buffer) : CVPixelBufferGetBytesPerRowOfPlane(buffer, plane)
            let rows = planes == 1 ? CVPixelBufferGetHeight(buffer) : CVPixelBufferGetHeightOfPlane(buffer, plane)
            let rowBytes = planes == 1 ? width * 4 : width
            let needed = stride * (rows - 1) + rowBytes
            let nominal = stride * rows
            // The bytes up to the next plane's start (or the end of the buffer's data): what the allocation gives it.
            let end = plane + 1 < planes ? bases[plane + 1] : bases[0] + total
            let allocated = end - bases[plane]
            print("T17 \(name) plane \(plane): bytesPerRow=\(stride) height=\(rows) rowBytes=\(rowBytes) abiReads=\(needed) stride*rows=\(nominal) allocated=\(allocated) dataSize=\(total)")
            #expect(stride >= rowBytes)
            #expect(nominal >= needed)
            #expect(allocated >= needed, "\(name) plane \(plane) holds \(allocated), the ABI reads \(needed)")
        }
    }

    /// A real camera, only when the app already has the permission: a test never asks for it.
    #if os(macOS)
    private func cameraReport(_ bridge: CoreBridge) async throws {
        let status = CameraCapture.authorizationStatus
        guard status == .authorized else {
            print("T17 camera: not run, authorization status \(status.rawValue) (a test does not ask for permission)")
            return
        }
        let got = Counter()
        let capture = CameraCapture()
        let sink: FrameSink = { buffer, rotation in
            if got.value < 3 {
                got.bump()
                print("T17 camera buffer format=\(CVPixelBufferGetPixelFormatType(buffer)) \(CVPixelBufferGetWidth(buffer))x\(CVPixelBufferGetHeight(buffer))")
                try? self.reportAndCheckPlanes("camera", buffer)
                try? bridge.pushVideo(buffer, rotation: rotation)
            }
        }
        do { try await capture.start(into: sink) } catch {
            print("T17 camera: could not start (\(error))")
            return
        }
        for _ in 0..<200 where got.value < 3 { try await Task.sleep(for: .milliseconds(25)) }
        capture.stop()
    }
    #endif

    @MainActor @Test(.enabled(if: server != nil, serverNote))
    func pushesOfTheWrongKindAreRefusedAndCountedNotDropped() async throws {
        let server = try #require(server)
        let (user, _) = liveUsers(server)
        let phone = try await registeredPhone(user, server, media: .custom)
        let floats = try #require(AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 48000, channels: 1, interleaved: false))
        let float = try #require(AVAudioPCMBuffer(pcmFormat: floats, frameCapacity: 960))
        float.frameLength = 960
        #expect(phone.pushAudio(float) == .unsupported)
        // Stereo has to be interleaved: the Core takes one run of samples.
        let planar = try #require(AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 48000, channels: 2, interleaved: false))
        let split = try #require(AVAudioPCMBuffer(pcmFormat: planar, frameCapacity: 960))
        split.frameLength = 960
        #expect(phone.pushAudio(split) == .unsupported)
        #expect(phone.pushAudio(try sineBuffer(rate: 48000, frequency: 440, start: 0, frames: 960)) == nil)
        let bgra = try makeBars(width: 640, height: 480, format: kCVPixelFormatType_32BGRA)
        #expect(phone.pushVideo(bgra, rotation: 0) == nil)
        #expect(phone.pushVideo(bgra, rotation: 45) == .unsupported)
        phone.isCameraEnabled = false
        #expect(phone.pushVideo(bgra, rotation: 0) == .wrongState)
        phone.isCameraEnabled = true
        phone.isMuted = true
        #expect(phone.isMuted)
        await phone.stop()
        phone.isMuted = false
        #expect(phone.isMuted, "a stopped phone refuses the change, so the property keeps its value")
    }
}
