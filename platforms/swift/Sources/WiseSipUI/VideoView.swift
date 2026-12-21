import AVFoundation
import CoreMedia
import SwiftUI
import WiseSip

/// Owns an `AVSampleBufferDisplayLayer` and feeds it the pictures of a call.
@MainActor final class VideoLayerHost {
    let layer = AVSampleBufferDisplayLayer()
    private var task: Task<Void, Never>?
    private weak var playing: Call?

    init() {
        layer.videoGravity = .resizeAspect
        layer.backgroundColor = CGColor(gray: 0, alpha: 1)
    }

    /// Shows `call`; does nothing when it is the call already shown.
    func play(_ call: Call) {
        if playing === call, task != nil { return }
        playing = call
        task?.cancel()
        // Enqueueing goes through the layer's renderer, which may be used from any thread.
        nonisolated(unsafe) let renderer = layer.sampleBufferRenderer
        let frames = call.videoFrames
        task = Task.detached {
            for await frame in frames {
                guard let buffer = frame.makePixelBuffer(), let sample = Self.sample(buffer) else { continue }
                if renderer.status == .failed { renderer.flush() }
                renderer.enqueue(sample)
            }
        }
    }

    func stop() {
        task?.cancel()
        task = nil
        playing = nil
    }

    private nonisolated static func sample(_ pixelBuffer: CVPixelBuffer) -> CMSampleBuffer? {
        var description: CMVideoFormatDescription?
        guard
            CMVideoFormatDescriptionCreateForImageBuffer(
                allocator: nil, imageBuffer: pixelBuffer, formatDescriptionOut: &description) == noErr,
            let description
        else { return nil }
        var timing = CMSampleTimingInfo(
            duration: .invalid, presentationTimeStamp: CMClockGetTime(CMClockGetHostTimeClock()),
            decodeTimeStamp: .invalid)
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

#if os(macOS)
import AppKit

/// A view whose layer is `layer`, resized with the view.
final class LayerView: NSView {
    init(layer hosted: CALayer) {
        super.init(frame: .zero)
        wantsLayer = true
        layer = hosted
    }
    required init?(coder: NSCoder) { nil }
}
#else
import UIKit

final class LayerView: UIView {
    private let hosted: CALayer
    init(layer hosted: CALayer) {
        self.hosted = hosted
        super.init(frame: .zero)
        layer.addSublayer(hosted)
    }
    required init?(coder: NSCoder) { nil }
    override func layoutSubviews() {
        super.layoutSubviews()
        hosted.frame = bounds
    }
}
#endif

#if os(macOS)
typealias PlatformRepresentable = NSViewRepresentable
#else
typealias PlatformRepresentable = UIViewRepresentable
#endif

/// The remote picture of a call, aspect-fit, in an `AVSampleBufferDisplayLayer`.
public struct VideoView: PlatformRepresentable {
    let call: Call

    public init(_ call: Call) { self.call = call }

    @MainActor public final class Coordinator { let host = VideoLayerHost() }
    public func makeCoordinator() -> Coordinator { Coordinator() }

    private func make(_ context: Context) -> LayerView {
        context.coordinator.host.play(call)
        return LayerView(layer: context.coordinator.host.layer)
    }

    #if os(macOS)
    public func makeNSView(context: Context) -> NSView { make(context) }
    public func updateNSView(_ view: NSView, context: Context) { context.coordinator.host.play(call) }
    public static func dismantleNSView(_ view: NSView, coordinator: Coordinator) { coordinator.host.stop() }
    #else
    public func makeUIView(context: Context) -> UIView { make(context) }
    public func updateUIView(_ view: UIView, context: Context) { context.coordinator.host.play(call) }
    public static func dismantleUIView(_ view: UIView, coordinator: Coordinator) { coordinator.host.stop() }
    #endif
}
