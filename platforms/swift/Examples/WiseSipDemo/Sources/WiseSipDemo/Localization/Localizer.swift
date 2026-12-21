import Foundation
import Observation

/// User-selectable app language persisted in `UserDefaults`.
enum AppLanguage: String, CaseIterable, Identifiable, Sendable {
    case system
    case en
    case uk
    case pl

    var id: String { rawValue }

    /// Native endonym for explicit languages, or `nil` for `.system` (which uses a localized label).
    var nativeEndonym: String? {
        switch self {
        case .system: nil
        case .en: "English"
        case .uk: "Українська"
        case .pl: "Polski"
        }
    }

    @MainActor
    func title(in localizer: Localizer) -> String {
        nativeEndonym ?? localizer.string(.languageSystem)
    }

    static let supportedCodes: [String] = ["en", "uk", "pl"]
}

/// Resolves localized strings from the app bundle for the active `AppLanguage`, updating SwiftUI views live.
@MainActor
@Observable
final class Localizer {
    static let storageKey = "appLanguage"

    var language: AppLanguage {
        didSet {
            defaults.set(language.rawValue, forKey: Self.storageKey)
        }
    }

    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private let resourceBundle: Bundle
    @ObservationIgnored private var lprojBundles: [String: Bundle] = [:]

    init(defaults: UserDefaults = .standard, bundle: Bundle = .main) {
        self.defaults = defaults
        self.resourceBundle = bundle
        if let raw = defaults.string(forKey: Self.storageKey), let saved = AppLanguage(rawValue: raw) {
            self.language = saved
        } else {
            self.language = .system
        }
    }

    /// The resolved language code (`en`, `uk`, or `pl`) for the current `language` setting.
    var resolvedCode: String {
        switch language {
        case .en, .uk, .pl:
            return language.rawValue
        case .system:
            return Bundle.preferredLocalizations(
                from: AppLanguage.supportedCodes,
                forPreferences: Locale.preferredLanguages
            ).first ?? "en"
        }
    }

    /// The `Locale` used for formatting interpolated arguments.
    var effectiveLocale: Locale {
        switch language {
        case .system: .autoupdatingCurrent
        case .en, .uk, .pl: Locale(identifier: language.rawValue)
        }
    }

    func string(_ key: L10n) -> String {
        let code = resolvedCode
        let primaryBundle = lprojBundle(for: code) ?? resourceBundle
        let sentinel = "\u{0000}\(key.rawValue)"
        let value = primaryBundle.localizedString(forKey: key.rawValue, value: sentinel, table: nil)
        if value != sentinel {
            return value
        }
        if code != "en", let fallbackBundle = lprojBundle(for: "en") {
            let fallback = fallbackBundle.localizedString(forKey: key.rawValue, value: sentinel, table: nil)
            if fallback != sentinel {
                return fallback
            }
        }
        return key.rawValue
    }

    func string(_ key: L10n, _ args: CVarArg...) -> String {
        let format = string(key)
        return String(format: format, locale: effectiveLocale, arguments: args)
    }

    func string(_ key: L10n, arguments: [String]) -> String {
        let format = string(key)
        return String(format: format, locale: effectiveLocale, arguments: arguments.map { $0 as CVarArg })
    }

    private func lprojBundle(for code: String) -> Bundle? {
        if let cached = lprojBundles[code] { return cached }
        guard let path = resourceBundle.path(forResource: code, ofType: "lproj"),
            let bundle = Bundle(path: path)
        else { return nil }
        lprojBundles[code] = bundle
        return bundle
    }
}
