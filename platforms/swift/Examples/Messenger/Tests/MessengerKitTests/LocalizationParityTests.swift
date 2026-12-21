import Foundation
import Testing

/// Every string table of the app (one per feature) has the same keys in English and in Ukrainian.
enum StringsParity {
    static let languages = ["en", "uk"]

    /// The app's source tree, found from this file: Tests/MessengerKitTests/<this file> up to the project directory.
    static var resources: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // MessengerKitTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // Examples/Messenger
            .appendingPathComponent("Sources/WiseSipMessenger/Resources")
    }

    /// The names of the tables (file names without ".strings") under any language folder of `resources`.
    static func tables(in resources: URL) throws -> [String] {
        var names = Set<String>()
        let folders = try FileManager.default.contentsOfDirectory(at: resources, includingPropertiesForKeys: nil)
            .filter { $0.pathExtension == "lproj" }
        for folder in folders {
            for file in try FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)
            where file.pathExtension == "strings" {
                names.insert(file.deletingPathExtension().lastPathComponent)
            }
        }
        return names.sorted()
    }

    static func load(table: String, language: String, in resources: URL) throws -> [String: String]? {
        let url = resources.appendingPathComponent("\(language).lproj/\(table).strings")
        guard FileManager.default.fileExists(atPath: url.path) else { return nil }
        var format = PropertyListSerialization.PropertyListFormat.openStep
        let plist = try PropertyListSerialization.propertyList(from: Data(contentsOf: url), options: [], format: &format)
        guard let dictionary = plist as? [String: String] else {
            throw CocoaError(.propertyListReadCorrupt)
        }
        return dictionary
    }

    /// The problems of one table, each naming the table and the key: a key in one language only, a table in one
    /// language only, an empty value.
    static func problems(table: String, tables: [String: [String: String]]) -> [String] {
        var found: [String] = []
        for language in languages where tables[language] == nil {
            found.append("\(table).strings: no table in \(language).lproj")
        }
        let present = languages.compactMap { language in tables[language].map { (language, $0) } }
        let allKeys = Set(present.flatMap { $0.1.keys })
        for key in allKeys.sorted() {
            for (language, strings) in present where strings[key] == nil {
                found.append("\(table).strings: key '\(key)' is missing from \(language).lproj")
            }
            for (language, strings) in present {
                if let value = strings[key], value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    found.append("\(table).strings: key '\(key)' is empty in \(language).lproj")
                }
            }
        }
        return found
    }
}

@Suite struct LocalizationParityTests {
    @Test func aKeyInOneLanguageOnlyIsNamedWithItsTable() {
        let found = StringsParity.problems(table: "Chats", tables: [
            "en": ["chat.title": "Chats", "chat.new": "New chat"],
            "uk": ["chat.title": "Чати", "chat.extra": "Зайве"],
        ])
        #expect(found.contains("Chats.strings: key 'chat.new' is missing from uk.lproj"))
        #expect(found.contains("Chats.strings: key 'chat.extra' is missing from en.lproj"))
        #expect(found.count == 2)
    }

    @Test func aTableInOneLanguageOnlyIsNamed() {
        let found = StringsParity.problems(table: "Calls", tables: ["en": ["call.title": "Calls"]])
        #expect(found == ["Calls.strings: no table in uk.lproj"])
    }

    @Test func everyTableUnderResourcesHasTheSameKeysInBothLanguages() throws {
        let resources = StringsParity.resources
        let tables = try StringsParity.tables(in: resources)
        #expect(tables.contains("Common"), "no Common.strings found under \(resources.path)")
        var all: [String] = []
        for table in tables {
            var byLanguage: [String: [String: String]] = [:]
            for language in StringsParity.languages {
                byLanguage[language] = try StringsParity.load(table: table, language: language, in: resources)
            }
            all += StringsParity.problems(table: table, tables: byLanguage)
        }
        #expect(all.isEmpty, "\(all.joined(separator: "; "))")
    }
}
