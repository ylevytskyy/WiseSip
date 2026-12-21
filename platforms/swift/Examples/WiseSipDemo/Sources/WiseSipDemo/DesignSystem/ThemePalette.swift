import SwiftUI

/// User-selectable appearance mode persisted in `UserDefaults`.
enum ThemeMode: String, CaseIterable, Identifiable, Sendable {
    case system
    case light
    case dark

    var id: String { rawValue }

    var colorScheme: ColorScheme? {
        switch self {
        case .system: nil
        case .light: .light
        case .dark: .dark
        }
    }

    var title: String {
        switch self {
        case .system: "System"
        case .light: "Light"
        case .dark: "Dark"
        }
    }
}

/// Semantic color palette resolved for either Light or Dark appearance.
struct ThemePalette: Equatable, Sendable {
    let stage: Color
    let panel: Color
    let card: Color
    let cardHover: Color
    let input: Color
    let hairline: Color
    let controlFill: Color

    let violet: Color
    let cyan: Color
    let green: Color
    let red: Color
    let amber: Color

    var brand: LinearGradient {
        LinearGradient(colors: [violet, cyan], startPoint: .topLeading, endPoint: .bottomTrailing)
    }

    static let dark = ThemePalette(
        stage: Color(red: 0.035, green: 0.04, blue: 0.065),
        panel: Color(red: 0.07, green: 0.075, blue: 0.105),
        card: Color.white.opacity(0.055),
        cardHover: Color.white.opacity(0.09),
        input: Color.black.opacity(0.28),
        hairline: Color.white.opacity(0.09),
        controlFill: Color.white.opacity(0.09),
        violet: Color(red: 0.51, green: 0.43, blue: 1.0),
        cyan: Color(red: 0.16, green: 0.82, blue: 0.94),
        green: Color(red: 0.20, green: 0.80, blue: 0.40),
        red: Color(red: 1.0, green: 0.29, blue: 0.26),
        amber: Color(red: 1.0, green: 0.72, blue: 0.22)
    )

    static let light = ThemePalette(
        stage: Color(red: 0.945, green: 0.952, blue: 0.972),
        panel: Color(red: 0.975, green: 0.978, blue: 0.990),
        card: Color.white.opacity(0.88),
        cardHover: Color.black.opacity(0.05),
        input: Color.black.opacity(0.045),
        hairline: Color.black.opacity(0.10),
        controlFill: Color.black.opacity(0.065),
        violet: Color(red: 0.40, green: 0.31, blue: 0.90),
        cyan: Color(red: 0.04, green: 0.58, blue: 0.72),
        green: Color(red: 0.10, green: 0.62, blue: 0.28),
        red: Color(red: 0.84, green: 0.17, blue: 0.16),
        amber: Color(red: 0.78, green: 0.48, blue: 0.02)
    )

    static func resolved(for scheme: ColorScheme) -> ThemePalette {
        scheme == .light ? .light : .dark
    }
}

private struct ThemePaletteKey: EnvironmentKey {
    static let defaultValue: ThemePalette = .dark
}

extension EnvironmentValues {
    var theme: ThemePalette {
        get { self[ThemePaletteKey.self] }
        set { self[ThemePaletteKey.self] = newValue }
    }
}

/// Applies `ThemeMode` to the window and injects the resolved `ThemePalette` into `@Environment(\.theme)`.
struct ThemeEnvironmentView<Content: View>: View {
    let mode: ThemeMode
    @ViewBuilder let content: () -> Content
    @Environment(\.colorScheme) private var systemColorScheme

    private var effectiveColorScheme: ColorScheme {
        mode.colorScheme ?? systemColorScheme
    }

    var body: some View {
        content()
            .environment(\.theme, ThemePalette.resolved(for: effectiveColorScheme))
            .preferredColorScheme(mode.colorScheme)
    }
}
