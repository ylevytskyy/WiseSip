import AppKit
import SwiftUI
import WiseSipDemoKit

/// Legacy static dark-palette tokens kept for source compatibility with un-migrated views.
/// Prefer `@Environment(\.theme)` (`ThemePalette`) and `DesignTokens` in new and migrated views.
enum Theme {
    static let violet = ThemePalette.dark.violet
    static let cyan = ThemePalette.dark.cyan
    static let green = ThemePalette.dark.green
    static let red = ThemePalette.dark.red
    static let amber = ThemePalette.dark.amber
    static let stage = ThemePalette.dark.stage
    static let panel = ThemePalette.dark.panel
    static let card = ThemePalette.dark.card
    static let hairline = ThemePalette.dark.hairline

    static let brand = ThemePalette.dark.brand

    /// The room the traffic lights need above a panel's first row.
    static let titleBarInset: CGFloat = 40
}

extension View {
    /// Liquid glass where the system has it, a material elsewhere.
    func glass(in shape: some Shape) -> some View {
        modifier(DSGlassModifier(shape: shape))
    }

    func card(radius: CGFloat = DesignTokens.Radius.md) -> some View {
        modifier(DSCardModifier(radius: radius))
    }
}

/// A button that gives way a little under the pointer.
struct PressStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed ? 0.93 : 1)
            .opacity(configuration.isPressed ? 0.8 : 1)
            .animation(.snappy(duration: 0.15), value: configuration.isPressed)
    }
}

/// The app's mark: a handset in a rounded square of the brand gradient.
struct BrandMark: View {
    var size: CGFloat = 28
    @Environment(\.theme) private var theme

    var body: some View {
        RoundedRectangle(cornerRadius: size * 0.28, style: .continuous)
            .fill(theme.brand)
            .frame(width: size, height: size)
            .overlay(
                Image(systemName: "phone.connection.fill")
                    .font(.system(size: size * 0.5, weight: .semibold))
                    .foregroundStyle(.white)
            )
            .shadow(color: theme.violet.opacity(0.45), radius: size * 0.3, y: size * 0.1)
            .accessibilityHidden(true)
    }

    /// The same mark as the Dock's icon; the bundle carries none.
    @MainActor static func dockIcon() -> NSImage? {
        let renderer = ImageRenderer(content: BrandMark(size: 208).frame(width: 256, height: 256))
        renderer.scale = 2
        return renderer.nsImage
    }
}

/// A round picture of a peer: initials on a colour of its own, or a figure for a number.
struct Avatar: View {
    let peer: Peer
    var size: CGFloat = 96

    var body: some View {
        let base = Color(hue: peer.hue, saturation: 0.55, brightness: 0.85)
        Circle()
            .fill(LinearGradient(colors: [base, base.opacity(0.55)], startPoint: .top, endPoint: .bottom))
            .frame(width: size, height: size)
            .overlay {
                if peer.initials.isEmpty {
                    Image(systemName: "person.fill").font(.system(size: size * 0.46))
                } else {
                    Text(peer.initials).font(.system(size: size * 0.38, weight: .semibold, design: .rounded))
                }
            }
            .foregroundStyle(.white)
            .overlay(Circle().stroke(.white.opacity(0.18)))
            .accessibilityHidden(true)
    }
}

/// Rings that leave an avatar while a call rings; still when motion is reduced.
struct PulseRings: View {
    var color: Color
    var size: CGFloat
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var animating = false

    var body: some View {
        ZStack {
            ForEach(0..<3, id: \.self) { i in
                Circle()
                    .stroke(color.opacity(0.5), lineWidth: 2)
                    .frame(width: size, height: size)
                    .scaleEffect(animating ? 1.9 : 1)
                    .opacity(animating ? 0 : 0.8)
                    .animation(
                        reduceMotion ? nil : .easeOut(duration: 2.1).repeatForever(autoreverses: false).delay(Double(i) * 0.7),
                        value: animating)
            }
        }
        .onAppear { animating = !reduceMotion }
        .accessibilityHidden(true)
    }
}

/// A small label in a capsule: a codec, a transport, a state.
struct Chip: View {
    let text: String
    var symbol: String?
    var tint: Color = .secondary

    var body: some View {
        HStack(spacing: 4) {
            if let symbol { Image(systemName: symbol).font(.system(size: 9, weight: .bold)) }
            Text(text).font(.system(size: 10.5, weight: .semibold)).lineLimit(1)
        }
        .fixedSize()
        .foregroundStyle(tint)
        .padding(.horizontal, 8).padding(.vertical, 4)
        .background(tint.opacity(0.14), in: Capsule())
    }
}

/// The twelve keys of a telephone.
struct KeypadView: View {
    var keySize: CGFloat = 52
    let onKey: (String) -> Void
    @Environment(\.theme) private var theme
    @Environment(Localizer.self) private var localizer

    private static let rows: [[(String, String)]] = [
        [("1", " "), ("2", "ABC"), ("3", "DEF")],
        [("4", "GHI"), ("5", "JKL"), ("6", "MNO")],
        [("7", "PQRS"), ("8", "TUV"), ("9", "WXYZ")],
        [("*", ""), ("0", "+"), ("#", "")],
    ]

    var body: some View {
        VStack(spacing: 9) {
            ForEach(Self.rows, id: \.first?.0) { row in
                HStack(spacing: 14) {
                    ForEach(row, id: \.0) { key in
                        Button { onKey(key.0) } label: {
                            VStack(spacing: -1) {
                                Text(key.0).font(.system(size: keySize * 0.42, weight: .medium, design: .rounded))
                                if !key.1.isEmpty {
                                    Text(key.1).font(.system(size: keySize * 0.16, weight: .semibold))
                                        .tracking(1).foregroundStyle(.secondary)
                                }
                            }
                            .frame(width: keySize, height: keySize)
                            .background(theme.controlFill, in: Circle())
                            .overlay(Circle().stroke(theme.hairline))
                            .contentShape(Circle())
                        }
                        .buttonStyle(PressStyle())
                        .accessibilityLabel(
                            key.0 == "*"
                                ? localizer.string(.dialerKeyStar)
                                : key.0 == "#" ? localizer.string(.dialerKeyHash) : key.0)
                    }
                }
            }
        }
    }
}
