import AVFoundation
import Foundation

enum AudioIOError: Error, Sendable {
    case microphoneAccessDenied
}

/// Where a run of the microphone puts what it captures.
typealias MicrophoneSink = @Sendable (AVAudioPCMBuffer) -> Void

/// What `MediaController` starts and stops for the microphone and the speaker (a test gives it a fake).
protocol AudioDriving: AnyObject, Sendable {
    /// Starts the speaker, and the microphone when `microphone` is true (which asks for permission when it
    /// was never asked). Throws `AudioIOError.microphoneAccessDenied` before anything runs when it is refused.
    /// What this run captures goes to `sink`, and to no other run's: a buffer of an earlier run that is still on its way
    /// goes to that run's sink.
    func start(microphone: Bool, into sink: @escaping MicrophoneSink) async throws
    /// Returns only when the device has really stopped.
    func stop()
    /// Queues the Core's decoded samples (mono, at the playback rate) for the speaker.
    func play(_ samples: [Int16])
}

/// A lock-protected ring of Int16 samples: a write beyond the capacity drops the oldest, a read beyond
/// the content is padded with silence.
final class PCMRing: @unchecked Sendable {
    // `lock` guards every stored property below.
    private let lock = NSLock()
    private var storage: [Int16]
    private var head = 0
    private var used = 0
    let capacity: Int

    init(capacity: Int) {
        precondition(capacity > 0)
        self.capacity = capacity
        storage = [Int16](repeating: 0, count: capacity)
    }

    var count: Int { lock.withLock { used } }

    func write(_ samples: [Int16]) {
        lock.withLock {
            let slice = samples.suffix(capacity)
            let overflow = used + slice.count - capacity
            if overflow > 0 {
                head = (head + overflow) % capacity
                used -= overflow
            }
            var tail = (head + used) % capacity
            for sample in slice {
                storage[tail] = sample
                tail = (tail + 1) % capacity
            }
            used += slice.count
        }
    }

    /// Fills `out` with `count` samples as floats in -1...1, silence where the ring is short.
    func read(into out: UnsafeMutablePointer<Float>, count: Int) {
        lock.withLock {
            let real = min(count, used)
            for index in 0..<real { out[index] = Float(storage[(head + index) % capacity]) / 32768 }
            head = (head + real) % capacity
            used -= real
            if real < count { (out + real).update(repeating: 0, count: count - real) }
        }
    }

    func clear() {
        lock.withLock {
            head = 0
            used = 0
        }
    }
}

/// Turns the microphone's buffers into what `ws_phone_push_audio` takes: 16-bit interleaved, at the input's own
/// rate and channel count (one or two). Only the sample format changes, and `AVAudioConverter` does it; a rate the
/// Core does not list (8000, 16000, 44100, 48000) is converted by the same framework to 48000.
/// One thread at a time: the microphone tap's.
final class MicrophoneConverter: @unchecked Sendable {
    private var inputFormat: AVAudioFormat?
    private var outputFormat: AVAudioFormat?
    private var converter: AVAudioConverter?

    private static let listedRates: Set<Double> = [8000, 16000, 44100, 48000]

    func convert(_ input: AVAudioPCMBuffer) -> AVAudioPCMBuffer? {
        if inputFormat != input.format {
            let rate = Self.listedRates.contains(input.format.sampleRate) ? input.format.sampleRate : 48000
            let channels: AVAudioChannelCount = input.format.channelCount >= 2 ? 2 : 1
            guard
                let output = AVAudioFormat(
                    commonFormat: .pcmFormatInt16, sampleRate: rate, channels: channels, interleaved: true),
                let made = AVAudioConverter(from: input.format, to: output)
            else { return nil }
            inputFormat = input.format
            outputFormat = output
            converter = made
        }
        guard let converter, let outputFormat else { return nil }
        let ratio = outputFormat.sampleRate / input.format.sampleRate
        let capacity = AVAudioFrameCount((Double(input.frameLength) * ratio).rounded(.up)) + 32
        guard let output = AVAudioPCMBuffer(pcmFormat: outputFormat, frameCapacity: capacity) else { return nil }
        let feed = Feed(input)
        var failure: NSError?
        let status = converter.convert(to: output, error: &failure) { _, inputStatus in
            guard let next = feed.take() else {
                inputStatus.pointee = .noDataNow
                return nil
            }
            inputStatus.pointee = .haveData
            return next
        }
        guard status != .error, output.frameLength > 0 else { return nil }
        return output
    }

    /// The one buffer a conversion is given.
    private final class Feed: @unchecked Sendable {
        private var buffer: AVAudioPCMBuffer?
        init(_ buffer: AVAudioPCMBuffer) { self.buffer = buffer }
        func take() -> AVAudioPCMBuffer? {
            defer { buffer = nil }
            return buffer
        }
    }
}

/// Microphone and speaker through one `AVAudioEngine`. The speaker plays what `play` is given at the Core's
/// playback rate; the microphone's buffers go to the sink of their run, on an audio thread, as 16-bit PCM.
final class AudioIO: AudioDriving, @unchecked Sendable {
    private let rate: Double
    private let voiceProcessing: Bool
    private let ring: PCMRing
    // `lock` guards `engine` and `capturing`.
    private let lock = NSLock()
    private var engine: AVAudioEngine?
    /// The engine has a tap on its input node. Only then may `stop` touch the input node: reading `inputNode`
    /// of a playback-only engine creates it and binds the input device, which asks for the microphone and
    /// can block.
    private var capturing = false

    /// - Parameters:
    ///   - rate: the Core's playback rate (what `play` is given).
    ///   - voiceProcessing: echo cancellation and noise suppression on the microphone path (default on).
    init(rate: Double = 48000, voiceProcessing: Bool = true) {
        self.rate = rate
        self.voiceProcessing = voiceProcessing
        ring = PCMRing(capacity: Int(rate / 5))  // 200 ms
    }

    static var microphoneAuthorizationStatus: AVAuthorizationStatus {
        AVCaptureDevice.authorizationStatus(for: .audio)
    }

    func play(_ samples: [Int16]) { ring.write(samples) }

    func start(microphone: Bool, into sink: @escaping MicrophoneSink) async throws {
        guard DeviceHooks.mayOpen("speaker and microphone (AudioIO)") else {
            throw DeviceHooks.Refused(what: "speaker and microphone (AudioIO)")
        }
        if microphone {
            switch Self.microphoneAuthorizationStatus {
            case .authorized: break
            case .notDetermined:
                guard await AVCaptureDevice.requestAccess(for: .audio) else {
                    throw AudioIOError.microphoneAccessDenied
                }
            default: throw AudioIOError.microphoneAccessDenied
            }
        }
        stop()
        let engine = AVAudioEngine()
        let ring = self.ring
        guard let format = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: rate, channels: 1, interleaved: false)
        else { return }
        let source = AVAudioSourceNode(format: format) { _, _, frames, audioBufferList in
            let buffers = UnsafeMutableAudioBufferListPointer(audioBufferList)
            for (index, buffer) in buffers.enumerated() {
                guard let out = buffer.mData?.assumingMemoryBound(to: Float.self) else { continue }
                let count = min(Int(frames), Int(buffer.mDataByteSize) / MemoryLayout<Float>.size)
                if index == 0 {
                    ring.read(into: out, count: count)
                } else if let first = buffers[0].mData {
                    memcpy(out, first, count * MemoryLayout<Float>.size)
                }
            }
            return noErr
        }
        engine.attach(source)
        engine.connect(source, to: engine.mainMixerNode, format: format)

        if microphone {
            let input = engine.inputNode
            if voiceProcessing { try input.setVoiceProcessingEnabled(true) }
            let converter = MicrophoneConverter()
            input.installTap(onBus: 0, bufferSize: 1024, format: nil) { buffer, _ in
                // The sink checks the run after the conversion, in one step with the push.
                if let converted = converter.convert(buffer) { sink(converted) }
            }
        }
        engine.prepare()
        do {
            try engine.start()
        } catch {
            if microphone { engine.inputNode.removeTap(onBus: 0) }
            throw error
        }
        lock.withLock {
            self.engine = engine
            self.capturing = microphone
        }
    }

    func stop() {
        let (running, hadTap) = lock.withLock { () -> (AVAudioEngine?, Bool) in
            defer {
                engine = nil
                capturing = false
            }
            return (engine, capturing)
        }
        ring.clear()
        guard let running else { return }
        if hadTap { running.inputNode.removeTap(onBus: 0) }
        running.stop()
    }
}
