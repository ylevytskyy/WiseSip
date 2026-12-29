# WiseSip Messenger

One SwiftUI app for macOS 14, iPhone and iPad (iOS 17) on the WiseSip Swift SDK: chats with end-to-end encrypted text, voice and video calls, call history, accounts and settings. Plan: `specs/swift-messenger-sample/m4-app.md`. This directory holds the skeleton; later slices add the features.

## Layout

- `project.yml`: the XcodeGen spec. Targets: the app `WiseSipMessenger` (iOS and macOS, bundle id `com.wisesip.messenger`, display name "WiseSip Messenger"), the framework `MessengerKit` (everything that can be tested without a window) and the macOS unit-test bundle `MessengerKitTests`.
- `Sources/MessengerKit`: logic without views (`Navigation.layout(horizontalSizeClass:)` so far).
- `Sources/WiseSipMessenger`: views and the string tables (`Resources/{en,uk}.lproj/<Feature>.strings`, one table per feature).
- `Tests/MessengerKitTests`: unit tests; `LocalizationParityTests` reads every `*.strings` table from the source tree and fails naming the table and the key that one language lacks.

## Generate

`Messenger.xcodeproj` is not committed. From the repository root, after `scripts/build-apple-xcframework.sh` (the Core, built once per checkout):

```sh
(cd platforms/swift/Examples/Messenger && xcodegen generate)
```

## Build, run, test

The gate does all of it: it generates the project, builds for macOS, an iPhone simulator and an iPad simulator with warnings as errors, and runs the unit tests. Logs go to `.logs/messenger/`.

```sh
ws-sim wise-sip -- scripts/verify-messenger-sample.sh build unit   # prints PASS build, PASS unit
scripts/verify-messenger-sample.sh unit                            # macOS only, no simulator
```

By hand, after generating: open `Messenger.xcodeproj` in Xcode and run the `WiseSipMessenger` scheme on My Mac or a simulator, or from the shell:

```sh
xcodebuild build -project platforms/swift/Examples/Messenger/Messenger.xcodeproj -scheme WiseSipMessenger -destination 'platform=macOS'
xcodebuild test  -project platforms/swift/Examples/Messenger/Messenger.xcodeproj -scheme WiseSipMessenger -destination 'platform=macOS'
```

Add `CODE_SIGNING_ALLOWED=NO` for a simulator destination. The Core has an arm64 simulator slice only, so a generic simulator build needs `ARCHS=arm64`.

## Layout of the screens

A compact width (iPhone) shows a tab bar: Chats, Calls, Settings. A regular width (iPad) and macOS show a split view: a sidebar switch for Chats, Calls and Settings, the list, and the conversation.

## Calls and names

- A call that ends stays on the call screen with its reason (busy, not found, declined…) for 3 seconds (`CallCenter.endedHold`) or until Close. A new call takes the screen at once. A call that only rang closes at once.
- A contact's name is typed in contact info and kept with the chat, per account. The chat list, the conversation, the call history and the call screens show it; without one they show the number.

## Security limits
What the app does not protect, by decision (M5 review, 2026-12-12):
- **Chat history at rest.** Texts are end-to-end encrypted on the wire, but the app stores every text sent and received in plain form in its SwiftData store (`Messenger.store` in the data directory; on macOS `~/Library/Application Support/WiseSipMessenger`). Only the OS protects it: FileVault on macOS, data protection on iOS. The end-to-end state beside it is sealed with a Keychain key.
- **Keychain on macOS.** The password and the end-to-end key use the data-protection keychain on iOS only. On macOS they go to the login keychain, where the accessibility class has no effect and the items are guarded by the keychain's access control alone (the app is ad-hoc signed and not sandboxed, see `specs/swift-messenger-sample/debt.md`).
- **Imported CA.** A CA file chosen in the account editor is trusted, on macOS in addition to the system's root certificates, so there it does not pin the PBX's certificate. On iOS those are [not found](../../../../docs/tls.md#ios-and-android): the app trusts the file alone, and a PBX with a public certificate needs one too.
