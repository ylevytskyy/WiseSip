import SwiftUI

/// Spacing, corner-radius, and typography tokens for `WiseSipDemo`.
enum DesignTokens {
    enum Spacing {
        static let xxs: CGFloat = 4
        static let xs: CGFloat = 6
        static let sm: CGFloat = 8
        static let md: CGFloat = 12
        static let lg: CGFloat = 16
        static let xl: CGFloat = 24
    }

    enum Radius {
        static let sm: CGFloat = 8
        static let md: CGFloat = 12
        static let lg: CGFloat = 14
    }

    enum Typography {
        static let title: Font = .system(size: 17, weight: .bold, design: .rounded)
        static let headline: Font = .headline
        static let subheadline: Font = .subheadline
        static let body: Font = .body
        static let caption: Font = .caption
        static let monoDigit: Font = .body.monospacedDigit()
    }
}
