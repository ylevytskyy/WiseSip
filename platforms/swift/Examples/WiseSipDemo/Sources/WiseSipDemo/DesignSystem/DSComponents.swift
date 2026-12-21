import SwiftUI

/// Theme-aware card container modifier backed by `@Environment(\.theme)`.
struct DSCardModifier: ViewModifier {
    var radius: CGFloat = DesignTokens.Radius.md
    @Environment(\.theme) private var theme

    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: radius, style: .continuous)
        content
            .background(theme.card, in: shape)
            .overlay(shape.stroke(theme.hairline))
    }
}

/// Theme-aware glass container modifier: Liquid Glass on macOS 26+, ultra-thin material elsewhere.
struct DSGlassModifier<S: Shape>: ViewModifier {
    let shape: S
    @Environment(\.theme) private var theme

    func body(content: Content) -> some View {
        if #available(macOS 26.0, *) {
            content.glassEffect(.regular, in: shape)
        } else {
            content
                .background(.ultraThinMaterial, in: shape)
                .overlay(shape.stroke(theme.hairline))
        }
    }
}

/// Reusable form field container with optional label, leading SF Symbol, help tooltip, and validation error.
struct DSField<Content: View>: View {
    var label: String?
    var symbol: String?
    var helpText: String?
    var error: String?
    @ViewBuilder let content: () -> Content

    @Environment(\.theme) private var theme

    init(
        label: String? = nil,
        symbol: String? = nil,
        helpText: String? = nil,
        error: String? = nil,
        @ViewBuilder content: @escaping () -> Content
    ) {
        self.label = label
        self.symbol = symbol
        self.helpText = helpText
        self.error = error
        self.content = content
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: DesignTokens.Radius.sm, style: .continuous)
        VStack(alignment: .leading, spacing: DesignTokens.Spacing.xxs) {
            if let label {
                Text(label)
                    .font(DesignTokens.Typography.caption)
                    .foregroundStyle(.secondary)
            }
            HStack(spacing: DesignTokens.Spacing.xs) {
                if let symbol {
                    Image(systemName: symbol)
                        .font(.system(size: 11))
                        .foregroundStyle(.tertiary)
                        .frame(width: 14)
                }
                content()
                    .textFieldStyle(.plain)
            }
            .padding(.horizontal, DesignTokens.Spacing.sm)
            .frame(minHeight: 30)
            .background(theme.input, in: shape)
            .overlay(shape.stroke(error == nil ? theme.hairline : theme.red))
            .help(helpText ?? "")

            if let error {
                Text(error)
                    .font(DesignTokens.Typography.caption)
                    .foregroundStyle(theme.red)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

/// Brand-gradient primary action button.
struct DSPrimaryButton: View {
    let title: String
    var symbol: String?
    var isLoading: Bool = false
    let action: () -> Void

    @Environment(\.theme) private var theme
    @Environment(\.isEnabled) private var isEnabled

    init(
        _ title: String,
        symbol: String? = nil,
        isLoading: Bool = false,
        action: @escaping () -> Void
    ) {
        self.title = title
        self.symbol = symbol
        self.isLoading = isLoading
        self.action = action
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: DesignTokens.Radius.sm, style: .continuous)
        Button(action: action) {
            HStack(spacing: DesignTokens.Spacing.xs) {
                if isLoading {
                    ProgressView().controlSize(.small)
                } else if let symbol {
                    Image(systemName: symbol)
                        .font(.system(size: 12, weight: .semibold))
                }
                Text(title).fontWeight(.semibold)
            }
            .foregroundStyle(.white)
            .padding(.horizontal, DesignTokens.Spacing.md)
            .frame(maxWidth: .infinity)
            .frame(height: 34)
            .background(theme.brand, in: shape)
            .opacity(isEnabled ? 1 : 0.45)
        }
        .buttonStyle(PressStyle())
    }
}

/// Secondary / neutral (or destructive) action button.
struct DSSecondaryButton: View {
    let title: String
    var symbol: String?
    var role: ButtonRole?
    let action: () -> Void

    @Environment(\.theme) private var theme
    @Environment(\.isEnabled) private var isEnabled

    init(
        _ title: String,
        symbol: String? = nil,
        role: ButtonRole? = nil,
        action: @escaping () -> Void
    ) {
        self.title = title
        self.symbol = symbol
        self.role = role
        self.action = action
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: DesignTokens.Radius.sm, style: .continuous)
        let isDestructive = role == .destructive
        Button(role: role, action: action) {
            HStack(spacing: DesignTokens.Spacing.xs) {
                if let symbol {
                    Image(systemName: symbol)
                        .font(.system(size: 12, weight: .medium))
                }
                Text(title).fontWeight(.medium)
            }
            .foregroundStyle(isDestructive ? theme.red : Color.primary)
            .padding(.horizontal, DesignTokens.Spacing.md)
            .frame(maxWidth: .infinity)
            .frame(height: 34)
            .background(isDestructive ? theme.red.opacity(0.12) : theme.controlFill, in: shape)
            .overlay(shape.stroke(isDestructive ? theme.red.opacity(0.28) : theme.hairline))
            .opacity(isEnabled ? 1 : 0.45)
        }
        .buttonStyle(PressStyle())
    }
}

/// Compact section header with optional trailing badge or count.
struct DSSectionHeader: View {
    let title: String
    var trailing: String?
    var trailingColor: Color?

    init(_ title: String, trailing: String? = nil, trailingColor: Color? = nil) {
        self.title = title
        self.trailing = trailing
        self.trailingColor = trailingColor
    }

    var body: some View {
        HStack(spacing: DesignTokens.Spacing.xs) {
            Text(title)
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(.secondary)
            Spacer(minLength: 0)
            if let trailing {
                Text(trailing)
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(trailingColor ?? .secondary)
            }
        }
    }
}
