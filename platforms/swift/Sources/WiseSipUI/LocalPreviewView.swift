import AVFoundation
import SwiftUI
import WiseSip

#if os(macOS)
import AppKit
#else
import UIKit
#endif

/// What the camera sees, mirrored like a mirror. Black with a crossed camera while no camera runs.
public struct LocalPreviewView: View {
    let phone: Phone
    @Environment(\.locale) private var locale

    public init(_ phone: Phone) { self.phone = phone }

    public var body: some View {
        ZStack {
            Color.black
            if let session = phone.cameraSession {
                PreviewLayerView(session: session)
            } else {
                Image(systemName: "video.slash.fill").foregroundStyle(.white.opacity(0.6))
                    .accessibilityHidden(true)
            }
        }
        .accessibilityLabel(L10n.string("preview.camera", locale))
    }
}

#if os(macOS)
private final class PreviewHost: NSView {
    let preview = AVCaptureVideoPreviewLayer()
    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layer = preview
        preview.videoGravity = .resizeAspectFill
        preview.transform = CATransform3DMakeScale(-1, 1, 1)
    }
    required init?(coder: NSCoder) { nil }
}

private struct PreviewLayerView: NSViewRepresentable {
    let session: AVCaptureSession
    func makeNSView(context: Context) -> NSView {
        let host = PreviewHost()
        host.preview.session = session
        return host
    }
    func updateNSView(_ view: NSView, context: Context) { (view as? PreviewHost)?.preview.session = session }
}
#else
private final class PreviewHost: UIView {
    override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }
    var preview: AVCaptureVideoPreviewLayer { layer as! AVCaptureVideoPreviewLayer }
}

private struct PreviewLayerView: UIViewRepresentable {
    let session: AVCaptureSession
    func makeUIView(context: Context) -> UIView {
        let host = PreviewHost()
        host.preview.session = session
        host.preview.videoGravity = .resizeAspectFill
        host.preview.transform = CATransform3DMakeScale(-1, 1, 1)
        return host
    }
    func updateUIView(_ view: UIView, context: Context) { (view as? PreviewHost)?.preview.session = session }
}
#endif
