# WiseSip Messenger (Expo)

An Expo (React Native) port of the Swift Messenger (`platforms/swift/Examples/Messenger`): chats with end-to-end encrypted text, voice and video calls, call history, accounts and settings. It follows the Swift app screen for screen and rule for rule. It runs for real on iOS and Android through the Expo module `wisesip-expo`, and on the web and in Jest on the app's own simulated phone.

Spec and plan: `specs/expo-messenger-sample/spec.md` and `plan.md`.

## Layout

| Folder | What it is |
| --- | --- |
| `src/kit` | The logic without views, ported from the Swift `MessengerKit` with its test cases: chats, conversation rules, the composer's byte limit, call history, accounts, navigation, launch options. |
| `src/model` | `AppModel`, the app's state over the phone: accounts, chats, calls, the dial guard. |
| `src/phone` | The phone: `wisesip-expo` on iOS and Android, the simulated phone on the web and in Jest. |
| `src/view` | The screens: `chats/`, `calls/`, `settings/`, the shell `App.tsx`. |
| `src/l10n` | The strings in English and Ukrainian, generated from the Swift Messenger's `.strings` tables (`node scripts/strings-to-ts.mjs`; `--check` fails when they differ). |
| `src/automation` | The runner the gate drives through launch options: it prints `MESSENGER …` lines. |

A narrow window (a phone) has a tab bar: Chats, Calls, Settings. A wide one (an iPad, a desktop browser) has a split view: the sections in a sidebar, the list, and the conversation. In portrait the sidebar starts hidden behind its button, as Swift's does.

## Run

Prerequisites: `npm install` here and in `../wisesip-expo`. For real chats and calls, the Docker PBX (`scripts/run-pbx.sh`): TLS on port 5071, CA at `docker/asterisk/tls/ca.pem`, accounts 1221–1224 with passwords `test<number>`.

```
scripts/run-expo-messenger.sh --web
scripts/run-expo-messenger.sh --ios
scripts/run-expo-messenger.sh --android
```

- **Web:** the app's export on `127.0.0.1:8098` (`WISESIP_WEB_PORT`), on the simulated phone. No PBX is needed.
- **iOS:** a debug build on the project's own simulator (`ws-sim wise-sip`), with Metro on port 8192 (`WISESIP_METRO_PORT`).
- **Android:** a release APK on the running emulator, which reaches the PBX at `10.0.2.2`.
- The ports differ from the softphone's, so both samples can run at once.
- Add accounts in Settings. A TLS account at a server with a private CA needs that CA's file, picked in the account editor.

## Launch options

The gate drives the app with a query: launch arguments on iOS, the link `wisesip-messenger://launch?<query>` on Android, the address on the web. Keys:
- `data-dir`, `account`, `transport`, `ca-file`, `ca-pem`, `media-encryption`, `key-exchange`, `ice`, `turn`, `turn-later`, `follow-network`, `synthetic`, `appearance`, `lang`, `seed`, `shots-dir`;
- `script`: steps such as `wait`, `text`, `call`, `call-audio`, `answer`, `accept-key`, `open`, `screen`, `screenshot`, `hang-up`, `quit`.

The full grammar is in `src/kit/launchOptions.ts`.

**Security:** only a development build (`__DEV__`), or a build made with `EXPO_PUBLIC_WISESIP_AUTOMATION=1`, reads launch options. Any other build ignores them and starts on its saved accounts. The gate's `release` stage checks this on both platforms. Only the `run-` and `verify-expo-messenger.sh` scripts and the web screens' throwaway export (`platforms/expo/verify/playwright.messenger.config.ts`) set the flag; never set it for a build you give to users.

## Verify

`scripts/verify-expo-messenger.sh [stage...]` runs the stages, by default all of them in this order. Each logs to `.logs/expo-messenger/verify-<stage>.log`. The script's header describes every check in full.

| Stage | What it proves |
| --- | --- |
| `logic` | Jest, `tsc`, lint with no warnings, and that the strings match the Swift tables. |
| `look-web` | Playwright on the web export, at phone and desktop sizes, light and dark. |
| `live-ios` | The app on the iPhone simulator (1221) and the Swift Mac Messenger (1222) over TLS exchange encrypted texts both ways and make a video call. |
| `live-android` | The same on an Android emulator (1223) with the Mac app as 1224. It uses only an `emulator-*` device; a phone is never touched. |
| `restart` | Chats and a pending key change survive a relaunch, on iOS and Android. |
| `release` | A build without the automation flag ignores launch options, on iOS and Android. |
| `shots` | The 7 Swift screens on iPhone, iPad and Android, light and dark (42 pictures in `.logs/expo-messenger/shots/`). |

The live stages, `restart`, `release` and `shots` need the PBX, an unlocked Mac screen and xcodegen; the Android stages also need a booted emulator (`WISESIP_ANDROID_SERIAL` picks one).

## Security limits

The app doesn't protect the following, by decision; they match the Swift Messenger's limits:
- **Chat history at rest.** Texts are end-to-end encrypted on the wire, but every text sent and received is stored as plain text in the app's SQLite store (`messenger.db` in the data directory). Only the OS protects it.
- **Keys.** Passwords are in `expo-secure-store`: the iOS Keychain (readable after the first unlock, on this device only) and Keystore-backed storage on Android. The end-to-end key is in the iOS Keychain and, on Android, in a file wrapped with an Android Keystore key (AES-GCM). The end-to-end state is a file in the app's data, sealed with the end-to-end key.
- **Imported CA.** Over TLS the app trusts the CAs in this file besides the [phone's own](../../../docs/tls.md#ios-and-android): only a PBX with a certificate from a private CA needs it.
- **Android launch links.** Android's own system log may record the link that opened the app, password included. Use test accounts only in links.
