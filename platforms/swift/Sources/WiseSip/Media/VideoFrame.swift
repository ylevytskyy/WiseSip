import CoreVideo

/// What a `VideoFrame` reads its picture from: the Core's retained frame (a test passes its own).
protocol CorePicture: AnyObject, Sendable {
    var width: Int { get }
    var height: Int { get }
    func copyNV12(into buffer: CVPixelBuffer) -> Bool
}

/// One picture of the remote video. It owns a retained frame of the Core and releases it when it goes.
public final class VideoFrame: Sendable {
    let core: any CorePicture

    init(core: any CorePicture) { self.core = core }

    public var width: Int { core.width }
    public var height: Int { core.height }

    /// The picture as a new NV12 pixel buffer (video range, IOSurface-backed so a display layer takes it);
    /// nil when the system cannot make the buffer. Safe to call from any thread.
    public func makePixelBuffer() -> CVPixelBuffer? {
        var buffer: CVPixelBuffer?
        let attributes = [kCVPixelBufferIOSurfacePropertiesKey as String: [String: Any]()] as CFDictionary
        guard
            CVPixelBufferCreate(
                nil, width, height, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, attributes, &buffer) == kCVReturnSuccess,
            let buffer, core.copyNV12(into: buffer)
        else { return nil }
        return buffer
    }
}
