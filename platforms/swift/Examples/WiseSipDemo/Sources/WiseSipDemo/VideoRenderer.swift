import AVFoundation
import AppKit
import CoreMedia
import CoreVideo
import SwiftUI

/// The sample's own renderer (the SDK's `VideoView` takes the pictures of a call itself, and the sample also counts
/// and keeps them). Feeds pixel buffers to an `AVSampleBufferDisplayLayer`. `enqueue` may be called from any thread.
final class VideoRenderer: @unchecked Sendable {
    // `AVSampleBufferDisplayLayer` is thread-safe for enqueueing; `lock` serializes our own access to it.
    private let lock = NSLock()
    // The layer is main-actor isolated; it is created on the main actor and then only handed to the view.
    // Enqueueing goes through its `sampleBufferRenderer`, captured once, which is safe from any thread.
    nonisolated(unsafe) let layer: AVSampleBufferDisplayLayer
    private nonisolated(unsafe) let renderer: AVSampleBufferVideoRenderer

    @MainActor init() {
        let l = AVSampleBufferDisplayLayer()
        l.videoGravity = .resizeAspect
        l.backgroundColor = NSColor.black.cgColor
        layer = l
        renderer = l.sampleBufferRenderer
    }

    /// Shows `pixelBuffer` immediately.
    func enqueue(_ pixelBuffer: CVPixelBuffer) {
        var desc: CMVideoFormatDescription?
        guard CMVideoFormatDescriptionCreateForImageBuffer(
            allocator: nil, imageBuffer: pixelBuffer, formatDescriptionOut: &desc) == noErr, let desc
        else { return }
        var timing = CMSampleTimingInfo(
            duration: .invalid, presentationTimeStamp: CMClockGetTime(CMClockGetHostTimeClock()), decodeTimeStamp: .invalid)
        var sample: CMSampleBuffer?
        guard CMSampleBufferCreateReadyWithImageBuffer(
            allocator: nil, imageBuffer: pixelBuffer, formatDescription: desc,
            sampleTiming: &timing, sampleBufferOut: &sample) == noErr, let sample
        else { return }
        if let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: true),
           CFArrayGetCount(attachments) > 0 {
            let dict = unsafeBitCast(CFArrayGetValueAtIndex(attachments, 0), to: CFMutableDictionary.self)
            CFDictionarySetValue(
                dict, Unmanaged.passUnretained(kCMSampleAttachmentKey_DisplayImmediately).toOpaque(),
                Unmanaged.passUnretained(kCFBooleanTrue).toOpaque())
        }
        lock.withLock {
            let r = renderer
            if r.status == .failed { r.flush() }
            r.enqueue(sample)
        }
    }

    /// Removes the current picture.
    func clear() {
        lock.withLock { renderer.flush(removingDisplayedImage: true) }
    }
}

/// SwiftUI view showing the pictures a `VideoRenderer` receives, aspect-fit.
struct VideoView: NSViewRepresentable {
    let renderer: VideoRenderer
    var mirrored: Bool

    init(renderer: VideoRenderer, mirrored: Bool = false) {
        self.renderer = renderer
        self.mirrored = mirrored
    }

    func makeNSView(context: Context) -> NSView {
        let view = NSView()
        view.wantsLayer = true
        view.layer = renderer.layer
        return view
    }

    func updateNSView(_ view: NSView, context: Context) {
        // SwiftUI keeps this NSView when `renderer` changes (the idle renderer, then each call's own): show the
        // current renderer's layer, or the stage stays on the first one and never shows a picture.
        if view.layer !== renderer.layer { view.layer = renderer.layer }
        view.layer?.transform = mirrored ? CATransform3DMakeScale(-1, 1, 1) : CATransform3DIdentity
    }
}
