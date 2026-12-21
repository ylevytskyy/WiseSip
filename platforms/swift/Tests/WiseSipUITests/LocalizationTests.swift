#if os(macOS)
import Foundation
import SwiftUI
import Testing

@testable import WiseSip
@testable import WiseSipUI

/// The call screens in English and Ukrainian.
@MainActor @Suite struct LocalizationTests {
    static let en = Locale(identifier: "en")
    static let uk = Locale(identifier: "uk")

    /// `Resources/<language>.lproj/Localizable.strings` of the WiseSipUI sources (this file is at Tests/WiseSipUITests/).
    static func table(_ language: String) throws -> [String: String] {
        var url = URL(fileURLWithPath: #filePath)
        for _ in 0..<3 { url.deleteLastPathComponent() }
        url = url.appending(path: "Sources/WiseSipUI/Resources/\(language).lproj/Localizable.strings")
        let dictionary = try #require(NSDictionary(contentsOf: url) as? [String: String], "no string file at \(url.path)")
        return dictionary
    }

    /// One line per key that only one of the two tables holds; empty when the keys are the same.
    static func parityProblems(en: [String: String], uk: [String: String]) -> [String] {
        en.keys.filter { uk[$0] == nil }.sorted().map { "key \"\($0)\" is in en only" }
            + uk.keys.filter { en[$0] == nil }.sorted().map { "key \"\($0)\" is in uk only" }
    }

    static func controls(muted: Bool, camera: Bool, held: Bool) -> CallControls {
        CallControls(
            isMuted: muted, isCameraEnabled: camera, isHeld: held, hasVideo: true, mute: { _ in }, camera: { _ in },
            hold: {}, resume: {}, sendDigits: { _ in }, end: {})
    }

    @Test func englishTitlesAreTodaysText() {
        let off = Self.controls(muted: false, camera: false, held: false)
        let on = Self.controls(muted: true, camera: true, held: true)
        let off1 = Control.allCases.map { off.title(for: $0, locale: Self.en) }
        let on1 = Control.allCases.map { on.title(for: $0, locale: Self.en) }
        #expect(off1 == ["Mute", "Start video", "Hold", "Keypad", "End"])
        #expect(on1 == ["Unmute", "Stop video", "Resume", "Keypad", "End"])
    }

    @Test func ukrainianTitlesForEachControlAndState() {
        let off = Self.controls(muted: false, camera: false, held: false)
        let on = Self.controls(muted: true, camera: true, held: true)
        #expect(Control.allCases.map { off.title(for: $0, locale: Self.uk) }
            == ["Вимкнути мікрофон", "Увімкнути відео", "Утримати", "Клавіатура", "Завершити"])
        #expect(Control.allCases.map { on.title(for: $0, locale: Self.uk) }
            == ["Увімкнути мікрофон", "Вимкнути відео", "Продовжити", "Клавіатура", "Завершити"])
    }

    @Test func otherTextsAreTranslatedAndEnglishIsUnchanged() {
        #expect(CallView.text(for: CallEnd(kind: .rejected, sipStatus: 486, reason: ""), locale: Self.en) == "Rejected (486)")
        #expect(CallView.text(for: CallEnd(kind: .rejected, sipStatus: 486, reason: ""), locale: Self.uk) == "Відхилено сервером (486)")
        #expect(CallView.text(for: CallEnd(kind: .busy, sipStatus: nil, reason: ""), locale: Self.en) == "Busy")
        #expect(CallView.text(for: CallEnd(kind: .busy, sipStatus: nil, reason: ""), locale: Self.uk) == "Зайнято")
        #expect(CallView.text(for: CallEnd(kind: .unknown(99), sipStatus: nil, reason: ""), locale: Self.uk) == "Виклик завершено")
        #expect(CallView.text(for: CallEnd(kind: .unknown(99), sipStatus: nil, reason: "Odd"), locale: Self.uk) == "Odd")
        #expect(PhoneError.busy.line(locale: Self.en) == "The phone is busy.")
        #expect(PhoneError.busy.line(locale: Self.uk) == "Телефон зайнятий.")
        #expect(CallControls.keyLabel("5", locale: Self.en) == "Key 5")
        #expect(CallControls.keyLabel("5", locale: Self.uk) == "Клавіша 5")
    }

    @Test func everyKeyHasAUkrainianText() throws {
        let en = try Self.table("en")
        let uk = try Self.table("uk")
        #expect(Self.parityProblems(en: en, uk: uk) == [])
        #expect(!en.isEmpty)
        for (key, value) in uk where !Self.sameInBothLanguages.contains(key) {
            #expect(value != en[key], "uk text of \(key) is the English one (add it to sameInBothLanguages if that is right)")
        }
    }

    /// Keys whose Ukrainian text is rightly the English one (none yet).
    static let sameInBothLanguages: Set<String> = []

    /// The format specifiers of a text (%@, %ld, %1$@ …), in order.
    static func specifiers(_ text: String) -> [String] {
        let regex = /%(?:\d+\$)?[-+ #0]*\d*(?:\.\d+)?(?:hh|h|ll|l|q|z|t|j)?[@dDuUxXoOfeEgGcCsSpaAF%]/
        return text.matches(of: regex).map { String($0.output) }.filter { $0 != "%%" }
    }

    @Test func everyTextHasTheSameSpecifiersInBothLanguages() throws {
        let en = try Self.table("en")
        let uk = try Self.table("uk")
        for (key, value) in en {
            #expect(Self.specifiers(value) == Self.specifiers(uk[key] ?? ""), "the specifiers of \(key) differ")
        }
        #expect(Self.specifiers("Rejected (%ld)") == ["%ld"])
        #expect(Self.specifiers("Key %@ and 100%%") == ["%@"])
    }

    @Test func aLanguageWithoutATableGetsEnglishWithItsDigits() {
        for id in ["ar_SA", "fa"] {
            #expect(CallView.text(for: CallEnd(kind: .rejected, sipStatus: 486, reason: ""), locale: Locale(identifier: id)) == "Rejected (486)")
        }
    }

    @Test func aKeyInOneFileOnlyIsNamed() {
        let problems = Self.parityProblems(en: ["a": "A", "only.en": "x"], uk: ["a": "Б", "only.uk": "y"])
        #expect(problems == ["key \"only.en\" is in en only", "key \"only.uk\" is in uk only"])
        #expect(Self.parityProblems(en: ["a": "A"], uk: ["a": "Б"]) == [])
    }
}

private typealias Control = CallControls.Control
#endif
