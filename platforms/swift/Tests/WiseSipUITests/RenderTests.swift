#if os(macOS)
import AppKit
import SwiftUI
import Testing

@testable import WiseSip
@testable import WiseSipUI

@MainActor
struct RenderTests {
    /// `.logs/ui/` of the repository: this file is at platforms/swift/Tests/WiseSipUITests/.
    static let outDir: URL = {
        var url = URL(fileURLWithPath: #filePath)
        for _ in 0..<5 { url.deleteLastPathComponent() }
        return url.appending(path: ".logs/ui")
    }()

    /// Renders `view` at 800x600, writes the PNG, returns its bytes and the number of distinct colours.
    static func render<V: View>(_ view: V, name: String) throws -> (data: Data, colours: Int) {
        try FileManager.default.createDirectory(at: outDir, withIntermediateDirectories: true)
        let renderer = ImageRenderer(content: view.frame(width: 800, height: 600))
        renderer.scale = 1
        let cg = try #require(renderer.cgImage)
        let rep = NSBitmapImageRep(cgImage: cg)
        let data = try #require(rep.representation(using: .png, properties: [:]))
        try data.write(to: outDir.appending(path: name))
        // Count the colours of the decoded image, whatever its pixel layout.
        let decoded = try #require(NSBitmapImageRep(data: data))
        var seen = Set<[UInt8]>()
        let bytes = try #require(decoded.bitmapData)
        let per = decoded.bitsPerPixel / 8
        for i in 0..<(decoded.pixelsWide * decoded.pixelsHigh) {
            seen.insert(Array(UnsafeBufferPointer(start: bytes + i * per, count: per)))
        }
        return (data, seen.count)
    }

    @Test func callViewRendersFourStates() throws {
        let end = CallEnd(kind: .declined, sipStatus: 603, reason: "Decline")
        let cases: [(String, Call)] = [
            ("calling", .preview(state: .calling, hasVideo: false)),
            ("active-video", .preview(state: .active, hasVideo: true)),
            ("hold", .preview(state: .active, hasVideo: false, isOnHold: true)),
            ("declined", .preview(state: .ended(end), hasVideo: false)),
        ]
        var all: [Data] = []
        for (name, call) in cases {
            let r = try Self.render(CallView(call), name: "swift-callview-\(name).png")
            #expect(r.colours > 50, "\(name): \(r.colours) colours")
            all.append(r.data)
        }
        #expect(Set(all).count == 4)
    }

    @Test func aCallViewOfACallOfAPhoneHasMuteCameraAndThePreview() throws {
        let phone = Phone.preview()
        let call = try phone.startCall(to: "1002", video: true)
        let view = CallView(call)
        let controls = view.controls
        #expect(controls.mute != nil, "no mute button")
        #expect(controls.camera != nil, "no camera button")
        #expect(view.showsPreview, "no preview")
        let withPhone = try Self.render(view, name: "swift-callview-of-a-phones-call.png")
        let alone = try Self.render(CallView(Call.preview(state: .calling, hasVideo: true)), name: "swift-callview-of-a-preview-call.png")
        #expect(withPhone.colours > 50 && alone.colours > 50)
    }

    @Test func theClockCountsFromWhenTheCallBecameActiveNotFromWhenTheViewWasMade() async throws {
        let call = Call.preview(state: .active, hasVideo: false)
        try await Task.sleep(for: .milliseconds(1200))
        let view = CallView(call)
        #expect(view.elapsed(at: Date()) >= 1, "the clock started with the view")
    }

    @Test(arguments: [
        (CallEnd.Kind.localHangup, nil, "You ended the call"),
        (.remoteHangup, nil, "The other side ended the call"),
        (.declined, 603, "Declined"),
        (.localDeclined, nil, "Declined"),
        (.busy, 486, "Busy"),
        (.notFound, 404, "Not found"),
        (.rejected, 403, "Rejected (403)"),
        (.rejected, nil, "Rejected"),
        (.noAnswer, 408, "No answer"),
        (.missed, nil, "Missed"),
        (.cancelled, nil, "Cancelled"),
    ])
    func theEndTextFollowsTheKindNotTheReason(kind: CallEnd.Kind, status: Int?, text: String) {
        let end = CallEnd(kind: kind, sipStatus: status, reason: "Decline")
        #expect(CallView.text(for: end) == text)
        #expect(CallView.text(for: CallEnd(kind: kind, sipStatus: status, reason: "")) == text)
    }

    @Test func anUnknownKindShowsTheReasonThereIsOrACallEnded() {
        #expect(CallView.text(for: CallEnd(kind: .unknown(99), reason: "Gone")) == "Gone")
        #expect(CallView.text(for: CallEnd(kind: .unknown(99))) == "Call ended")
    }

    @Test func aPreviewCallBringsAPreviewPhoneAlong() {
        let view = CallView(.preview(state: .active, hasVideo: true))
        #expect(view.controls.mute != nil && view.controls.camera != nil && view.showsPreview)
    }

    @Test func incomingViewRendersWithAndWithoutVideo() throws {
        let video = try Self.render(
            IncomingCallView(.preview(state: .incoming, remote: "1021", direction: .incoming, hasVideo: true)),
            name: "swift-incoming-video.png")
        let audio = try Self.render(
            IncomingCallView(.preview(state: .incoming, remote: "1021", direction: .incoming, hasVideo: false)),
            name: "swift-incoming-audio.png")
        #expect(video.data != audio.data)
        #expect(video.colours > 50 && audio.colours > 50)
    }

    @Test func controlsReachTheRecorder() {
        final class Recorder { var log: [String] = [] }
        func make(_ r: Recorder, held: Bool) -> CallControls {
            CallControls(
                isMuted: false, isCameraEnabled: true, isHeld: held, hasVideo: true,
                mute: { r.log.append("mute \($0)") }, camera: { r.log.append("camera \($0)") },
                hold: { r.log.append("hold") }, resume: { r.log.append("resume") },
                sendDigits: { r.log.append("dtmf \($0)") }, end: { r.log.append("end") })
        }
        let r = Recorder()
        let live = make(r, held: false)
        live.perform(.mute)
        live.perform(.camera)
        live.perform(.hold)
        live.press("5")
        live.perform(.end)
        let held = make(r, held: true)
        held.perform(.hold)
        #expect(r.log == ["mute true", "camera false", "hold", "dtmf 5", "end", "resume"])
        #expect(live.title(for: .hold, locale: Locale(identifier: "en")) == "Hold")
        #expect(held.title(for: .hold, locale: Locale(identifier: "en")) == "Resume")
    }
}
#endif
