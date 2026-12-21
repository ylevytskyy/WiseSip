import SwiftUI
import WiseSip

/// The buttons of a call: mute, camera, hold or resume, keypad, end. It holds no call: the owner passes the
/// state to show and the action each button runs, so a test can record them. `CallView` builds it for a call.
public struct CallControls: View {
    public enum Control: Sendable, CaseIterable { case mute, camera, hold, keypad, end }

    let isMuted: Bool
    let isCameraEnabled: Bool
    let isHeld: Bool
    let hasVideo: Bool
    let mute: ((Bool) -> Void)?
    let camera: ((Bool) -> Void)?
    let hold: () -> Void
    let resume: () -> Void
    let sendDigits: (String) -> Void
    let end: () -> Void
    @State private var showsKeypad = false
    @Environment(\.locale) private var locale

    /// `mute` and `camera` are nil when no phone is known: the button is left out. The camera button is
    /// shown for a call with video only. Each closure gets what the button asks for (`mute(true)` mutes).
    public init(
        isMuted: Bool, isCameraEnabled: Bool, isHeld: Bool, hasVideo: Bool,
        mute: ((Bool) -> Void)?, camera: ((Bool) -> Void)?, hold: @escaping () -> Void,
        resume: @escaping () -> Void, sendDigits: @escaping (String) -> Void, end: @escaping () -> Void
    ) {
        self.isMuted = isMuted
        self.isCameraEnabled = isCameraEnabled
        self.isHeld = isHeld
        self.hasVideo = hasVideo
        self.mute = mute
        self.camera = camera
        self.hold = hold
        self.resume = resume
        self.sendDigits = sendDigits
        self.end = end
    }

    /// The text of a button in `locale` (en or uk; any other language gets English). Without a locale, the language
    /// of the process, as for any text of the app.
    public func title(for control: Control, locale: Locale? = nil) -> String {
        switch control {
        case .mute: L10n.string(isMuted ? "call.unmute" : "call.mute", locale)
        case .camera: L10n.string(isCameraEnabled ? "call.stop_video" : "call.start_video", locale)
        case .hold: L10n.string(isHeld ? "call.resume" : "call.hold", locale)
        case .keypad: L10n.string("call.keypad", locale)
        case .end: L10n.string("call.end", locale)
        }
    }

    /// The spoken label of a key of the keypad.
    static func keyLabel(_ key: String, locale: Locale? = nil) -> String { L10n.string("call.key", locale, key) }

    func symbol(for control: Control) -> String {
        switch control {
        case .mute: isMuted ? "mic.slash.fill" : "mic.fill"
        case .camera: isCameraEnabled ? "video.fill" : "video.slash.fill"
        case .hold: isHeld ? "play.fill" : "pause.fill"
        case .keypad: "circle.grid.3x3.fill"
        case .end: "phone.down.fill"
        }
    }

    /// Runs what the button of `control` does (the keypad button opens the keypad).
    func perform(_ control: Control) {
        switch control {
        case .mute: mute?(!isMuted)
        case .camera: camera?(!isCameraEnabled)
        case .hold: if isHeld { resume() } else { hold() }
        case .keypad: showsKeypad.toggle()
        case .end: end()
        }
    }

    func press(_ digit: String) { sendDigits(digit) }

    public var body: some View {
        HStack(alignment: .top, spacing: 14) {
            if mute != nil { button(.mute, isOn: isMuted) }
            if camera != nil, hasVideo { button(.camera, isOn: !isCameraEnabled) }
            button(.hold, isOn: isHeld)
            button(.keypad, isOn: showsKeypad)
                .popover(isPresented: $showsKeypad) { keypad }
            button(.end, fill: .red)
        }
        .padding(.horizontal, 18).padding(.vertical, 12)
        .background(.black.opacity(0.45), in: RoundedRectangle(cornerRadius: 24, style: .continuous))
    }

    private func button(_ control: Control, isOn: Bool = false, fill: Color? = nil) -> some View {
        Button { perform(control) } label: {
            VStack(spacing: 5) {
                Image(systemName: symbol(for: control)).font(.system(size: 18, weight: .semibold))
                    .foregroundStyle(isOn && fill == nil ? Color.black : .white)
                    .frame(width: 48, height: 48)
                    .background(Circle().fill(fill ?? (isOn ? Color.white : Color.white.opacity(0.18))))
                Text(title(for: control, locale: locale)).font(.system(size: 11, weight: .medium)).foregroundStyle(.white)
            }
        }
        .buttonStyle(.plain)
        .accessibilityLabel(title(for: control, locale: locale))
    }

    private var keypad: some View {
        VStack(spacing: 8) {
            ForEach([["1", "2", "3"], ["4", "5", "6"], ["7", "8", "9"], ["*", "0", "#"]], id: \.self) { row in
                HStack(spacing: 8) {
                    ForEach(row, id: \.self) { key in
                        Button(key) { press(key) }
                            .font(.system(size: 20, weight: .medium, design: .rounded))
                            .frame(width: 48, height: 40)
                            .accessibilityLabel(Self.keyLabel(key, locale: locale))
                    }
                }
            }
        }
        .padding(14)
    }
}

extension PhoneError {
    /// One line for the screen, in `locale` (nil: the language of the process).
    func line(locale: Locale? = nil) -> String {
        switch self {
        case .wrongState: L10n.string("call.error.wrong_state", locale)
        case .noSuchCall: L10n.string("call.error.no_such_call", locale)
        case .stopped: L10n.string("call.error.stopped", locale)
        case .notRegistered: L10n.string("call.error.not_registered", locale)
        case .busy: L10n.string("call.error.busy", locale)
        default: L10n.string("call.error.refused", locale, "\(self)")
        }
    }
}

/// The texts of this package (`Resources/<language>.lproj/Localizable.strings`), keyed by name.
enum L10n {
    /// The format `key` in the language `locale` asks for among the package's languages (English when it has none of
    /// them), filled with `arguments`. A nil `locale` uses the language of the process.
    static func string(_ key: String, _ locale: Locale? = nil, _ arguments: CVarArg...) -> String {
        let format: String
        // Numbers are written as the language of the text writes them: a locale without a table of its own gets English
        // text, so English digits too (not the digits of an Arabic or Persian locale inside an English sentence).
        var formatLocale: Locale?
        if let locale,
           let language = Bundle.preferredLocalizations(from: Bundle.module.localizations, forPreferences: [locale.identifier(.bcp47)]).first,
           let path = Bundle.module.path(forResource: language, ofType: "lproj"), let bundle = Bundle(path: path) {
            format = bundle.localizedString(forKey: key, value: nil, table: nil)
            formatLocale = Locale(identifier: language)
        } else {
            format = Bundle.module.localizedString(forKey: key, value: nil, table: nil)
        }
        return arguments.isEmpty ? format : String(format: format, locale: formatLocale, arguments: arguments)
    }
}
