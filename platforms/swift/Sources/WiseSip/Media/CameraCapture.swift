import AVFoundation
import CoreMedia
import CoreVideo
import Foundation

/// Which camera of a phone captures.
public enum CameraPosition: Sendable, Equatable { case front, back }

enum CameraError: Error, Sendable {
    case accessDenied
    case noCamera
    case cannotConfigure
}

/// Where a run of the camera puts a captured picture, with the degrees clockwise that make it upright.
typealias FrameSink = @Sendable (CVPixelBuffer, _ rotation: Int) -> Void

/// What `MediaController` starts and stops for the camera (a test gives it a fake).
protocol CameraDriving: AnyObject, Sendable {
    /// Asks for permission when it was never asked, then starts the capture; throws when refused. What this run captures
    /// goes to `sink`, and to no other run's: a picture of an earlier run that is still on its way goes to that run's sink.
    func start(into sink: @escaping FrameSink) async throws
    /// Returns only when the capture has really stopped.
    func stop()
    /// The running capture session, for a preview; nil when nothing runs.
    var session: AVCaptureSession? { get }
    /// Captures from this camera from now on (a running capture switches); a driver with one camera ignores it.
    func setPosition(_ position: CameraPosition) async throws
}

extension CameraDriving {
    func setPosition(_ position: CameraPosition) async throws {}
}

/// Captures the default (or a named) camera as NV12 and hands each buffer, unconverted, to the sink of its run, on a
/// capture queue, at no more than 15 a second (the rate the Core sends). Every conversion is the Core's.
final class CameraCapture: CameraDriving, @unchecked Sendable {
    private let deviceName: String?
    let queue = DispatchQueue(label: "wisesip.camera.session")
    private let sampleQueue = DispatchQueue(label: "wisesip.camera.samples")
    private let lock = NSLock()
    // Written on `queue` under `lock`; read by `session` under `lock`.
    private var running: AVCaptureSession?
    private var wanted = CameraPosition.front

    /// The delegate of the newest run (its capture holds it weakly). Used on `queue` only.
    private var delegate: Delegate?

    /// - Parameter deviceName: localized name or unique id of a camera; nil selects the default.
    init(deviceName: String? = nil) { self.deviceName = deviceName }

    static var authorizationStatus: AVAuthorizationStatus { AVCaptureDevice.authorizationStatus(for: .video) }

    var session: AVCaptureSession? { lock.withLock { running } }

    func start(into sink: @escaping FrameSink) async throws {
        guard DeviceHooks.mayOpen("camera (CameraCapture)") else { throw DeviceHooks.Refused(what: "camera (CameraCapture)") }
        switch Self.authorizationStatus {
        case .authorized: break
        case .notDetermined:
            guard await AVCaptureDevice.requestAccess(for: .video) else { throw CameraError.accessDenied }
        default: throw CameraError.accessDenied
        }
        try await withCheckedThrowingContinuation { (done: CheckedContinuation<Void, Error>) in
            queue.async {
                do {
                    try self.startOnQueue(sink)
                    done.resume()
                } catch {
                    done.resume(throwing: error)
                }
            }
        }
    }

    /// Waits for the capture to stop: never called on `queue` or on the main actor (the runner calls it on its executor).
    func stop() { queue.sync { stopOnQueue() } }

    private func stopOnQueue() {
        let stopping = lock.withLock {
            defer { running = nil }
            return running
        }
        stopping?.stopRunning()
        delegate = nil
    }

    private func startOnQueue(_ sink: @escaping FrameSink) throws {
        stopOnQueue()  // what still runs delivers into an earlier run's sink
        guard let device = findDevice() else { throw CameraError.noCamera }
        let session = AVCaptureSession()
        session.beginConfiguration()
        let input = try AVCaptureDeviceInput(device: device)
        guard session.canAddInput(input) else { throw CameraError.cannotConfigure }
        session.addInput(input)
        if session.canSetSessionPreset(.hd1280x720) { session.sessionPreset = .hd1280x720 }
        let output = AVCaptureVideoDataOutput()
        output.alwaysDiscardsLateVideoFrames = true
        output.videoSettings = [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        ]
        let delegate = Delegate(onFrame: sink)
        self.delegate = delegate
        output.setSampleBufferDelegate(delegate, queue: sampleQueue)
        guard session.canAddOutput(output) else { throw CameraError.cannotConfigure }
        session.addOutput(output)
        session.commitConfiguration()
        #if os(iOS)
        connectRotation(of: device, output: output)
        #endif
        session.startRunning()
        lock.withLock { running = session }
    }

    #if os(iOS)
    func setPosition(_ position: CameraPosition) async throws {
        let session: AVCaptureSession? = lock.withLock {
            wanted = position
            return running
        }
        guard let session else { return }
        nonisolated(unsafe) let target = session
        await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
            queue.async {
                defer { done.resume() }
                guard let device = self.findDevice(), let input = try? AVCaptureDeviceInput(device: device) else { return }
                guard let output = target.outputs.compactMap({ $0 as? AVCaptureVideoDataOutput }).first else { return }
                target.beginConfiguration()
                for old in target.inputs { target.removeInput(old) }
                if target.canAddInput(input) { target.addInput(input) }
                target.commitConfiguration()
                self.connectRotation(of: device, output: output)
            }
        }
    }

    /// Pictures leave the sensor in its own orientation: each frame is sent with the angle (clockwise, a multiple of
    /// 90) that makes it upright, and nothing is mirrored.
    private func connectRotation(of device: AVCaptureDevice, output: AVCaptureVideoDataOutput) {
        if let connection = output.connection(with: .video), connection.isVideoMirroringSupported {
            connection.automaticallyAdjustsVideoMirroring = false
            connection.isVideoMirrored = false
        }
        let coordinator = RotationSource(AVCaptureDevice.RotationCoordinator(device: device, previewLayer: nil))
        delegate?.setRotation { coordinator.degrees }
    }

    private final class RotationSource: @unchecked Sendable {
        private let coordinator: AVCaptureDevice.RotationCoordinator
        init(_ coordinator: AVCaptureDevice.RotationCoordinator) { self.coordinator = coordinator }
        var degrees: Int {
            let angle = Int(coordinator.videoRotationAngleForHorizonLevelCapture.rounded())
            return ((angle + 45) / 90 * 90) % 360
        }
    }
    #endif

    private func findDevice() -> AVCaptureDevice? {
        #if os(iOS)
        if deviceName == nil {
            let position = lock.withLock { wanted }
            return AVCaptureDevice.default(
                .builtInWideAngleCamera, for: .video, position: position == .back ? .back : .front)
        }
        #endif
        guard let name = deviceName else { return AVCaptureDevice.default(for: .video) }
        let found = AVCaptureDevice.DiscoverySession(
            deviceTypes: [.builtInWideAngleCamera, .external, .continuityCamera],
            mediaType: .video, position: .unspecified
        ).devices
        return found.first { $0.localizedName == name || $0.uniqueID == name }
    }

    private final class Delegate: NSObject, AVCaptureVideoDataOutputSampleBufferDelegate, @unchecked Sendable {
        let onFrame: FrameSink
        // `lock` guards `lastDelivered`.
        private let lock = NSLock()
        private var lastDelivered = -Double.infinity
        private var rotation: @Sendable () -> Int = { 0 }
        private static let minInterval = 1.0 / 15.0 - 0.004

        init(onFrame: @escaping FrameSink) { self.onFrame = onFrame }

        func setRotation(_ next: @escaping @Sendable () -> Int) { lock.withLock { rotation = next } }

        func captureOutput(
            _ output: AVCaptureOutput, didOutput sampleBuffer: CMSampleBuffer, from connection: AVCaptureConnection
        ) {
            guard let buffer = CMSampleBufferGetImageBuffer(sampleBuffer) else { return }
            let time = CMTimeGetSeconds(CMSampleBufferGetPresentationTimeStamp(sampleBuffer))
            let (due, degrees) = lock.withLock { () -> (Bool, @Sendable () -> Int) in
                guard time - lastDelivered >= Self.minInterval else { return (false, rotation) }
                lastDelivered = time
                return (true, rotation)
            }
            // A Mac's camera hands out upright pictures; on an iPhone the rotation comes from the device's orientation.
            if due { onFrame(buffer, degrees()) }
        }
    }
}
