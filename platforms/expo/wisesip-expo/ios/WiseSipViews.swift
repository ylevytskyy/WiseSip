import AVFoundation
import CoreMedia
import ExpoModulesCore
import UIKit

/// Where the views find the calls and the camera: the one `PhoneHost` of the module (set while it has `Accounts`).
@MainActor enum Live {
    static var host: PhoneHost?
}

/// The pictures drawn by a view, counted from any thread.
private final class Counter: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    func bump() { lock.withLock { count += 1 } }
    var value: Int { lock.withLock { count } }
    func reset() { lock.withLock { count = 0 } }
}

/// The remote pictures of one call, aspect fill or fit (`scaling`), in an `AVSampleBufferDisplayLayer` that `Call.videoFrames` feeds.
public final class WiseSipVideoView: ExpoView {
    let onFrames = EventDispatcher()
    private let layerHost = AVSampleBufferDisplayLayer()
    private let drawn = Counter()
    private var callID: String?
    private var task: Task<Void, Never>?
    private var timer: Timer?
    private var lastReported = -1

    public required init(appContext: AppContext? = nil) {
        super.init(appContext: appContext)
        clipsToBounds = true
        layerHost.videoGravity = .resizeAspectFill
        layerHost.backgroundColor = CGColor(gray: 0, alpha: 1)
        layer.addSublayer(layerHost)
        // Retries to find the call (its id may reach the view before the Accounts has it) and tells JavaScript the count.
        timer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] timer in
            guard let self else { timer.invalidate(); return }
            MainActor.assumeIsolated { self.tick() }
        }
    }

    deinit { task?.cancel() }

    /// `fit` shows all of the picture with bars (Swift WiseSipUI's `VideoView`); anything else fills the view, cropped.
    func setScaling(_ scaling: String) {
        layerHost.videoGravity = scaling == "fit" ? .resizeAspect : .resizeAspectFill
    }

    public override func layoutSubviews() {
        super.layoutSubviews()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        layerHost.frame = bounds
        CATransaction.commit()
    }

    func setCall(_ id: String) {
        guard id != callID else { return }
        callID = id
        task?.cancel()
        task = nil
        drawn.reset()
        lastReported = -1
        attach()
    }

    private func attach() {
        guard task == nil, let callID, let call = MainActor.assumeIsolated({ Live.host?.liveCall(callID) }) else { return }
        // Enqueueing goes through the layer's renderer, which may be used from any thread.
        nonisolated(unsafe) let renderer = layerHost.sampleBufferRenderer
        let frames = call.videoFrames
        let drawn = drawn
        task = Task.detached {
            for await frame in frames {
                guard let buffer = frame.makePixelBuffer(), let sample = Self.sample(buffer) else { continue }
                if renderer.status == .failed { renderer.flush() }
                renderer.enqueue(sample)
                drawn.bump()
            }
        }
    }

    private func tick() {
        attach()
        let n = drawn.value
        if n != lastReported, n > 0 {
            lastReported = n
            onFrames(["count": n])
        }
    }

    private nonisolated static func sample(_ pixelBuffer: CVPixelBuffer) -> CMSampleBuffer? {
        var description: CMVideoFormatDescription?
        guard
            CMVideoFormatDescriptionCreateForImageBuffer(
                allocator: nil, imageBuffer: pixelBuffer, formatDescriptionOut: &description) == noErr,
            let description
        else { return nil }
        var timing = CMSampleTimingInfo(
            duration: .invalid, presentationTimeStamp: CMClockGetTime(CMClockGetHostTimeClock()), decodeTimeStamp: .invalid)
        var sample: CMSampleBuffer?
        guard
            CMSampleBufferCreateReadyWithImageBuffer(
                allocator: nil, imageBuffer: pixelBuffer, formatDescription: description, sampleTiming: &timing,
                sampleBufferOut: &sample) == noErr, let sample
        else { return nil }
        if let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: true),
            CFArrayGetCount(attachments) > 0
        {
            let dictionary = unsafeBitCast(CFArrayGetValueAtIndex(attachments, 0), to: CFMutableDictionary.self)
            CFDictionarySetValue(
                dictionary, Unmanaged.passUnretained(kCMSampleAttachmentKey_DisplayImmediately).toOpaque(),
                Unmanaged.passUnretained(kCFBooleanTrue).toOpaque())
        }
        return sample
    }
}

private final class GridView: UIView {
    override init(frame: CGRect) { super.init(frame: frame); backgroundColor = .clear; isOpaque = false }
    required init?(coder: NSCoder) { fatalError() }
    override func draw(_ rect: CGRect) {
        let gap = bounds.width * 0.08, cell = (bounds.width - gap * 2) / 3
        UIColor(white: 1, alpha: 0.6).setFill()
        for row in 0..<3 { for col in 0..<3 {
            UIBezierPath(roundedRect: CGRect(x: CGFloat(col) * (cell + gap), y: CGFloat(row) * (cell + gap), width: cell, height: cell), cornerRadius: cell * 0.2).fill()
        } }
    }
}

/// What the camera sees, mirrored, aspect fill (as the SDK's `LocalPreviewView`); with synthetic media no camera runs, so
/// a test-pattern tile stands in (as the macOS demo's self view).
public final class WiseSipPreviewView: ExpoView {
    private let preview = AVCaptureVideoPreviewLayer()
    private let placeholder = GridView()
    private let caption = UILabel()
    private var timer: Timer?

    public required init(appContext: AppContext? = nil) {
        super.init(appContext: appContext)
        clipsToBounds = true
        backgroundColor = UIColor(white: 0.1, alpha: 1)
        preview.videoGravity = .resizeAspectFill
        preview.transform = CATransform3DMakeScale(-1, 1, 1)
        layer.addSublayer(preview)
        addSubview(placeholder)
        caption.text = "Test pattern"
        caption.font = .systemFont(ofSize: 10, weight: .semibold)
        caption.textColor = UIColor(white: 1, alpha: 0.8)
        caption.textAlignment = .center
        addSubview(caption)
        timer = Timer.scheduledTimer(withTimeInterval: 0.5, repeats: true) { [weak self] timer in
            guard let self else { timer.invalidate(); return }
            MainActor.assumeIsolated { self.refresh() }
        }
        refresh()
    }

    private func refresh() {
        let session = Live.host?.cameraSession
        if preview.session !== session { preview.session = session }
        preview.isHidden = session == nil
        placeholder.isHidden = session != nil
        caption.isHidden = session != nil
    }

    public override func layoutSubviews() {
        super.layoutSubviews()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        preview.frame = bounds
        CATransaction.commit()
        let side = min(bounds.width, bounds.height) * 0.4
        placeholder.frame = CGRect(x: (bounds.width - side) / 2, y: (bounds.height - side) / 2 - 6, width: side, height: side)
        caption.frame = CGRect(x: 0, y: placeholder.frame.maxY + 4, width: bounds.width, height: 14)
    }
}
