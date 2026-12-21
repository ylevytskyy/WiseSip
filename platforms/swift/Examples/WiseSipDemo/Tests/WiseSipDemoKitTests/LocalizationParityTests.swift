import Foundation
import Testing

@Suite struct LocalizationParityTests {
    private static let locales = ["en", "uk", "pl"]

    private static var demoProjectRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // WiseSipDemoKitTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // Examples/WiseSipDemo
    }

    private static func stringsURL(for locale: String) -> URL {
        demoProjectRoot
            .appendingPathComponent("Sources/WiseSipDemo/Resources/\(locale).lproj/Localizable.strings")
    }

    private static func loadStrings(for locale: String) throws -> [String: String] {
        let url = stringsURL(for: locale)
        let data = try Data(contentsOf: url)
        var format = PropertyListSerialization.PropertyListFormat.openStep
        let plist = try PropertyListSerialization.propertyList(from: data, options: [], format: &format)
        return try #require(plist as? [String: String], "Expected [String: String] dictionary in \(locale).lproj/Localizable.strings")
    }

    private static func extractFormatSpecifiers(from value: String) -> [String] {
        // Replace escaped percent literals first so %% is not misread as a specifier.
        let sanitized = value.replacingOccurrences(of: "%%", with: "")
        let pattern = /%(?:\d+\$)?[-+# 0]*(?:\d+)?(?:\.\d+)?(?:hh|h|ll|l|q|z|t|j)?[@dDiIuUxXoOfFeEgGcCsSp]/
        return sanitized.matches(of: pattern).map { String($0.0) }
    }

    private static func parseL10nKeys() throws -> [String] {
        let l10nURL = demoProjectRoot
            .appendingPathComponent("Sources/WiseSipDemo/Localization/L10n.swift")
        let source = try String(contentsOf: l10nURL, encoding: .utf8)
        let pattern = /\bcase\s+[A-Za-z_][A-Za-z0-9_]*\s*=\s*"([^"]+)"/
        return source.matches(of: pattern).map { String($0.1) }
    }

    @Test func allStringsFilesParseCleanlyAndAreNonEmpty() throws {
        for locale in Self.locales {
            let table = try Self.loadStrings(for: locale)
            #expect(!table.isEmpty, "Strings table for \(locale) should not be empty")
            for (key, value) in table {
                #expect(
                    !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                    "Empty value for key '\(key)' in \(locale).lproj"
                )
            }
        }
    }

    @Test func allLocalesHaveExactKeyParityWithEnglish() throws {
        let en = try Self.loadStrings(for: "en")
        let enKeys = Set(en.keys)

        for locale in ["uk", "pl"] {
            let table = try Self.loadStrings(for: locale)
            let localeKeys = Set(table.keys)

            let missing = enKeys.subtracting(localeKeys).sorted()
            let orphan = localeKeys.subtracting(enKeys).sorted()

            #expect(missing.isEmpty, "Missing keys in \(locale).lproj: \(missing)")
            #expect(orphan.isEmpty, "Orphan keys in \(locale).lproj: \(orphan)")
        }
    }

    @Test func formatSpecifiersMatchAcrossAllLocales() throws {
        let en = try Self.loadStrings(for: "en")
        let uk = try Self.loadStrings(for: "uk")
        let pl = try Self.loadStrings(for: "pl")

        for (key, enValue) in en.sorted(by: { $0.key < $1.key }) {
            let expected = Self.extractFormatSpecifiers(from: enValue)
            for (locale, table) in [("uk", uk), ("pl", pl)] {
                let value = try #require(table[key], "Missing key '\(key)' in \(locale)")
                let actual = Self.extractFormatSpecifiers(from: value)
                #expect(
                    actual == expected,
                    "Format specifier mismatch for '\(key)' in \(locale): expected \(expected), got \(actual)"
                )
            }
        }
    }

    @Test func everyL10nCaseMatchesEnglishStringsTable() throws {
        let l10nKeys = try Self.parseL10nKeys()
        #expect(!l10nKeys.isEmpty, "Expected to parse L10n cases from L10n.swift")
        #expect(Set(l10nKeys).count == l10nKeys.count, "Duplicate rawValue keys in L10n.swift")

        let en = try Self.loadStrings(for: "en")
        let l10nSet = Set(l10nKeys)
        let enSet = Set(en.keys)

        let missingInEn = l10nSet.subtracting(enSet).sorted()
        let unusedInEn = enSet.subtracting(l10nSet).sorted()

        #expect(missingInEn.isEmpty, "L10n keys missing from en.lproj/Localizable.strings: \(missingInEn)")
        #expect(unusedInEn.isEmpty, "Unused keys in en.lproj/Localizable.strings not present in L10n.swift: \(unusedInEn)")
    }
}
