import SwiftUI
import WiseSip

/// An incoming call: who calls, and the answers.
public struct IncomingCallView: View {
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

    public var body: some View {
        ZStack {
            Backdrop()
            VStack(spacing: 10) {
                Spacer()
                Avatar(name: title, size: 112)
                Text(title).font(.system(size: 28, weight: .bold, design: .rounded)).foregroundStyle(.white)
                    .lineLimit(1)
                Text(L10n.string(call.hasVideo ? "incoming.video" : "incoming.audio", locale))
                    .font(.system(size: 16, weight: .medium)).foregroundStyle(.white.opacity(0.85))
                Spacer()
                if let error {
                    Text(error).font(.system(size: 13, weight: .medium)).foregroundStyle(.yellow).lineLimit(1)
                }
                HStack(spacing: 16) {
                    if call.hasVideo {
                        answerButton(L10n.string("incoming.answer_video", locale), symbol: "video.fill", fill: .green) { () throws(PhoneError) in try call.answer(video: true) }
                    }
                    answerButton(L10n.string("incoming.answer", locale), symbol: "phone.fill", fill: .green) { () throws(PhoneError) in try call.answer(video: false) }
                    answerButton(L10n.string("incoming.decline", locale), symbol: "phone.down.fill", fill: .red) { () throws(PhoneError) in try call.decline() }
                }
                .padding(.bottom, 28)
            }
        }
        .clipped()
    }

    private func answerButton(
        _ title: String, symbol: String, fill: Color, action: @escaping () throws(PhoneError) -> Void
    ) -> some View {
        Button {
            do throws(PhoneError) { try action(); error = nil } catch { self.error = error.line(locale: locale) }
        } label: {
            VStack(spacing: 6) {
                Image(systemName: symbol).font(.system(size: 20, weight: .semibold)).foregroundStyle(.white)
                    .frame(width: 56, height: 56).background(Circle().fill(fill))
                Text(title).font(.system(size: 12, weight: .medium)).foregroundStyle(.white)
            }
        }
        .buttonStyle(.plain)
        .accessibilityLabel(title)
    }
}
