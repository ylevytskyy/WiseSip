import SwiftUI
import WiseSip

/// A call on the screen: the remote picture (or the remote's name), your own picture in a corner, the state as
/// text and the controls. Mute, camera and the preview are those of the call's phone.
public struct CallView: View {
    let call: Call
    private let name: String?
    @State private var error: String?
    @Environment(\.locale) private var locale

    /// Shows the user part of the far end's address ("1213" for "sip:1213@host").
    public init(_ call: Call) { self.init(call, name: nil) }

    /// Shows `name`, the app's own name for the person at the far end; without one (nil or blank) the user part of the address.
    public init(_ call: Call, name: String?) {
        self.call = call
        self.name = name
    }

    var title: String { RemoteName.text(name: name, remote: call.remote) }

    private var phone: Phone? { call.phone }

    var showsPreview: Bool { phone != nil && call.hasVideo && !isEnded }

    private var isEnded: Bool { if case .ended = call.state { true } else { false } }

    public var body: some View {
        ZStack {
            Backdrop()
            if call.hasVideo, call.state == .active, !call.isRemoteOnHold { VideoView(call) }
            VStack(spacing: 8) {
                if !(call.hasVideo && call.state == .active && !call.isOnHold && !call.isRemoteOnHold) {
                    Spacer()
                    Avatar(name: title, size: 112)
                }
                Text(title).font(.system(size: 28, weight: .bold, design: .rounded)).foregroundStyle(.white)
                    .lineLimit(1)
                status
                if !(call.hasVideo && call.state == .active) { Spacer() }
            }
            .padding(.top, call.hasVideo && call.state == .active ? 18 : 0)
            .frame(maxHeight: .infinity, alignment: .top)

            VStack {
                Spacer()
                HStack {
                    Spacer()
                    if let phone, call.hasVideo, !isEnded {
                        LocalPreviewView(phone)
                            .frame(width: 160, height: 120)
                            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                            .overlay(RoundedRectangle(cornerRadius: 12).stroke(.white.opacity(0.4), lineWidth: 1))
                    }
                }
                .padding(.horizontal, 20)
                if let error {
                    Text(error).font(.system(size: 13, weight: .medium)).foregroundStyle(.yellow).lineLimit(1)
                }
                if !isEnded { controls.padding(.bottom, 20).padding(.top, 8) } else { Spacer().frame(height: 20) }
            }
        }
        .clipped()
    }

    @ViewBuilder private var status: some View {
        switch call.state {
        case .calling: statusText(L10n.string("call.status.calling", locale))
        case .ringing: statusText(L10n.string("call.status.ringing", locale))
        case .incoming: statusText(L10n.string("call.status.incoming", locale))
        case .active:
            if call.isOnHold {
                statusText(L10n.string("call.status.on_hold", locale))
            } else if call.isRemoteOnHold {
                statusText(L10n.string("call.status.held_remote", locale))
            } else {
                TimelineView(.periodic(from: call.activeSince ?? Date(), by: 1)) { context in
                    statusText(Self.clock(elapsed(at: context.date)))
                        .monospacedDigit()
                }
            }
        case .ended(let end): statusText(Self.text(for: end, locale: locale))
        }
    }

    private func statusText(_ text: String) -> some View {
        Text(text).font(.system(size: 16, weight: .medium)).foregroundStyle(.white.opacity(0.85))
            .padding(.horizontal, 12).padding(.vertical, 4)
            .background(.black.opacity(0.35), in: Capsule())
    }

    var controls: CallControls {
        CallControls(
            isMuted: phone?.isMuted ?? false, isCameraEnabled: phone?.isCameraEnabled ?? true,
            isHeld: call.isOnHold, hasVideo: call.hasVideo,
            mute: phone.map { phone in { phone.isMuted = $0 } },
            camera: phone.map { phone in { phone.isCameraEnabled = $0 } },
            hold: { run { () throws(PhoneError) in try call.hold() } }, resume: { run { () throws(PhoneError) in try call.resume() } },
            sendDigits: { digit in run { () throws(PhoneError) in try call.sendDTMF(digit) } }, end: { run { () throws(PhoneError) in try call.hangUp() } })
    }

    private func run(_ command: () throws(PhoneError) -> Void) {
        do throws(PhoneError) { try command(); error = nil } catch { self.error = error.line(locale: locale) }
    }

    /// Seconds the call has been active at `now`.
    func elapsed(at now: Date) -> TimeInterval { now.timeIntervalSince(call.activeSince ?? now) }

    static func clock(_ seconds: TimeInterval) -> String {
        let total = max(0, Int(seconds))
        return String(format: "%02d:%02d", total / 60, total % 60)
    }

    /// The kind of the end decides the text; the Core's reason only fills in for a kind this package does not know.
    static func text(for end: CallEnd, locale: Locale? = nil) -> String {
        switch end.kind {
        case .localHangup: L10n.string("call.end.local_hangup", locale)
        case .remoteHangup: L10n.string("call.end.remote_hangup", locale)
        case .declined, .localDeclined: L10n.string("call.end.declined", locale)
        case .busy: L10n.string("call.end.busy", locale)
        case .notFound: L10n.string("call.end.not_found", locale)
        case .rejected: end.sipStatus.map { L10n.string("call.end.rejected_status", locale, Int($0)) } ?? L10n.string("call.end.rejected", locale)
        case .noAnswer: L10n.string("call.end.no_answer", locale)
        case .missed: L10n.string("call.end.missed", locale)
        case .cancelled: L10n.string("call.end.cancelled", locale)
        case .network: L10n.string("call.end.network", locale)
        case .media: L10n.string("call.end.media", locale)
        case .invalidTarget: L10n.string("call.end.invalid_target", locale)
        case .mediaTimeout: L10n.string("call.end.media_timeout", locale)
        case .sessionExpired: L10n.string("call.end.session_expired", locale)
        case .noAck: L10n.string("call.end.no_ack", locale)
        case .registrationLost: L10n.string("call.end.registration_lost", locale)
        case .phoneStopped: L10n.string("call.end.phone_stopped", locale)
        case .unknown: end.reason.isEmpty ? L10n.string("call.end.unknown", locale) : end.reason
        }
    }
}

/// Dark, with two soft lights.
struct Backdrop: View {
    var body: some View {
        ZStack {
            LinearGradient(colors: [Color(red: 0.07, green: 0.07, blue: 0.14), Color(red: 0.02, green: 0.03, blue: 0.07)],
                startPoint: .top, endPoint: .bottom)
            RadialGradient(colors: [Color.purple.opacity(0.35), .clear], center: .topLeading, startRadius: 0, endRadius: 500)
            RadialGradient(colors: [Color.cyan.opacity(0.22), .clear], center: .bottomTrailing, startRadius: 0, endRadius: 500)
        }
        .accessibilityHidden(true)
    }
}

/// The first letter of a name on a coloured disc.
struct Avatar: View {
    let name: String
    let size: CGFloat

    var body: some View {
        ZStack {
            Circle().fill(LinearGradient(colors: [.purple, .cyan], startPoint: .topLeading, endPoint: .bottomTrailing))
            Text(String(name.first ?? "?").uppercased())
                .font(.system(size: size * 0.45, weight: .bold, design: .rounded)).foregroundStyle(.white)
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}
